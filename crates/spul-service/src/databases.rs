//! The databases of slices, built once. Creating a cluster and applying the
//! migrations takes most of the time a slice takes to start, and gives the
//! same databases each time. So the first server of some databases is shut
//! down once they are built, and each slice gets a server of its own on a
//! copy of that cluster. Slices share nothing, roles and settings included.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use spul_protocol::tool::ToolResult;
use tokio::sync::Mutex;

use crate::postgres::{sql_files, unreadable, Postgres, Template};

/// Builds each set of databases once, and keeps it until it is dropped or
/// their migrations change. Clones share what they keep.
#[derive(Debug, Clone, Default)]
pub struct Databases(Arc<Mutex<HashMap<Vec<String>, Built>>>);

#[derive(Debug)]
struct Built {
    /// The hash of the migrations it was built from.
    from: [u8; 32],
    template: Arc<Template>,
}

impl Databases {
    /// Starts a server with `databases`, each by the directory of its
    /// migrations, as they leave it. A migration that fails is a tool error
    /// that names it.
    pub async fn serve(&self, databases: &BTreeMap<String, PathBuf>) -> ToolResult<Postgres> {
        let Some(from) = hash(databases)? else {
            return build(databases).await;
        };
        let names: Vec<String> = databases.keys().cloned().collect();
        // Held while they are built, so that slices starting together build
        // them once.
        let mut kept = self.0.lock().await;
        let template = match kept.get(&names) {
            Some(built) if built.from == from => built.template.clone(),
            _ => {
                let template = Arc::new(build(databases).await?.into_template().await?);
                // A migration saved while they were built may be in them or
                // not, so they are for this slice alone.
                if hash(databases)? == Some(from) {
                    let template = template.clone();
                    kept.insert(names, Built { from, template });
                }
                template
            }
        };
        drop(kept);
        template.serve().await
    }

    #[cfg(test)]
    async fn kept(&self, databases: &BTreeMap<String, PathBuf>) -> Option<Arc<Template>> {
        let names: Vec<String> = databases.keys().cloned().collect();
        Some(self.0.lock().await.get(&names)?.template.clone())
    }

    /// Deletes what it keeps. Servers already started go on.
    pub async fn forget(&self) {
        self.0.lock().await.clear();
    }
}

async fn build(databases: &BTreeMap<String, PathBuf>) -> ToolResult<Postgres> {
    let postgres = Postgres::start().await?;
    for (name, migrations) in databases {
        if let Err(e) = postgres.create(name, migrations).await {
            let _ = postgres.stop().await;
            return Err(e);
        }
    }
    Ok(postgres)
}

/// The hash of all the migrations, or `None` when one reads something else,
/// which could change unseen.
fn hash(databases: &BTreeMap<String, PathBuf>) -> ToolResult<Option<[u8; 32]>> {
    let mut hasher = Sha256::new();
    let mut add = |bytes: &[u8]| {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    for (name, dir) in databases {
        let unreadable = |e| unreadable(name, dir, &e);
        let files = sql_files(dir).map_err(unreadable)?;
        add(name.as_bytes());
        add(&(files.len() as u64).to_le_bytes());
        for file in files {
            let sql = std::fs::read(&file).map_err(unreadable)?;
            if reads_elsewhere(&String::from_utf8_lossy(&sql)) {
                return Ok(None);
            }
            add(file.file_name().unwrap_or_default().as_encoded_bytes());
            add(&sql);
        }
    }
    Ok(Some(hasher.finalize().into()))
}

/// Whether a migration may read more than itself: another file, a command's
/// output or the environment. Text that only looks like it costs speed.
fn reads_elsewhere(sql: &str) -> bool {
    let sql = sql.to_lowercase();
    // psql's own commands: \i and \ir, \copy, \!, \set and \getenv.
    let commands = ["\\i", "\\copy", "\\!", "\\set", "\\getenv"];
    // The server's: functions such as pg_read_file and lo_import.
    let functions = ["pg_read_", "pg_ls_", "pg_stat_file", "lo_import"];
    if commands.iter().chain(&functions).any(|c| sql.contains(c)) {
        return true;
    }
    // COPY from a file or a program, not the rows that follow it.
    sql.split(';').any(|statement| {
        let words: Vec<&str> = statement.split_whitespace().collect();
        words.contains(&"copy")
            && words
                .windows(2)
                .any(|w| w[0] == "from" && (w[1].contains('\'') || w[1] == "program"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_migration_that_reads_more_than_itself_is_told_apart() {
        for sql in [
            "\\i seed.sql",
            "SELECT 1; \\ir ../seed.sql",
            "\\copy t from 'rows.csv'",
            "\\set today `date`",
            "COPY t (a, b)\n  FROM '/srv/rows.csv' WITH (FORMAT csv);",
            "copy t from program 'curl x';",
            "INSERT INTO t VALUES (pg_read_file('/etc/hostname'));",
            "COPY t FROM'/srv/rows.csv'",
            "CREATE FOREIGN TABLE f (n int) SERVER files;",
        ] {
            assert!(reads_elsewhere(sql), "{sql}");
        }
        for sql in [
            "CREATE TABLE copies (n int);",
            "COPY t (a) FROM stdin;\n1\n\\.\n",
            "\\restrict abc\nSELECT 1;",
            "INSERT INTO t SELECT a FROM u;",
        ] {
            assert!(!reads_elsewhere(sql), "{sql}");
        }
    }

    #[tokio::test]
    async fn databases_whose_files_went_are_built_again() {
        let databases = Databases::default();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("1.sql"), "CREATE TABLE t (n int);").unwrap();
        let from = BTreeMap::from([("cart".to_owned(), dir.path().to_path_buf())]);
        match databases.serve(&from).await {
            Ok(pg) => pg.stop().await.unwrap(),
            Err(e) if std::env::var("SPUL_REQUIRE_POSTGRES").as_deref() == Ok("1") => panic!("{e}"),
            Err(e) => return eprintln!("skipped: {e}"),
        }
        // As a cleaner of temporary files does.
        let kept = databases.kept(&from).await.unwrap();
        std::fs::remove_dir_all(kept.dir()).unwrap();
        let pg = databases.serve(&from).await.unwrap();
        pg.query("cart", "SELECT n FROM t").await.unwrap();
        pg.stop().await.unwrap();
    }
}
