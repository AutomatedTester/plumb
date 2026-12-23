//! The databases of slices, built once. Creating a cluster and applying the
//! migrations takes most of the time a slice takes to start. So the first
//! server of some databases is shut down once they are built, and each slice
//! gets a server of its own on a copy of that cluster. Slices share nothing,
//! roles and settings included.
//!
//! Migrations whose result may differ the next time, because they read
//! another file or write the time, are applied for each slice. What a
//! column's default gives the rows they insert is not looked for: such a row
//! has the time, or the random id, of when the databases were built.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use spul_protocol::tool::ToolResult;

use crate::postgres::{sql_files, unreadable, Postgres, Template};

/// Builds each set of databases once, and keeps it until it is dropped or
/// their migrations change. Clones share what they keep.
#[derive(Debug, Clone, Default)]
pub struct Databases(Arc<Mutex<HashMap<Vec<String>, Slot>>>);

/// What is kept of one set of databases. Locked while they are built, so
/// that slices starting together build them once.
type Slot = Arc<tokio::sync::Mutex<Option<Built>>>;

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
        let slot = self.slot(databases);
        let mut kept = slot.lock().await;
        if let Some(built) = kept.as_ref().filter(|built| built.from == from) {
            let template = built.template.clone();
            drop(kept);
            if let Ok(postgres) = template.clone().serve().await {
                return Ok(postgres);
            }
            // Something cleaned up temporary files, or moved Postgres: they
            // are built again, unless another slice has done so by now.
            kept = slot.lock().await;
            if let Some(built) = kept.as_ref().filter(|b| b.from == from) {
                if !Arc::ptr_eq(&built.template, &template) {
                    let template = built.template.clone();
                    drop(kept);
                    return template.serve().await;
                }
            }
        }
        *kept = None;
        let template = Arc::new(build(databases).await?.into_template().await?);
        // A migration saved while they were built may be in them or not, so
        // they are for this slice alone.
        if hash(databases)? == Some(from) {
            let template = template.clone();
            *kept = Some(Built { from, template });
        }
        drop(kept);
        template.serve().await
    }

    fn slot(&self, databases: &BTreeMap<String, PathBuf>) -> Slot {
        let names = databases.keys().cloned().collect();
        let mut slots = self.0.lock().expect("databases lock");
        slots.entry(names).or_default().clone()
    }

    /// Deletes what it keeps. Servers already started go on.
    pub fn forget(&self) {
        self.0.lock().expect("databases lock").clear();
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

/// The hash of all the migrations, or `None` when they may do something else
/// the next time, though they are the same.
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
            let text = String::from_utf8_lossy(&sql).to_lowercase();
            if reads_elsewhere(&text) || writes_the_time(&text) {
                return Ok(None);
            }
            add(file.file_name().unwrap_or_default().as_encoded_bytes());
            add(&sql);
        }
    }
    Ok(Some(hasher.finalize().into()))
}

/// Whether a migration may read more than itself: another file, a command's
/// output, another server or the environment. `sql` is in lower case. Text
/// that only looks like it costs speed.
fn reads_elsewhere(sql: &str) -> bool {
    // psql's own commands: \i and \ir, \copy, \!, \set and \getenv.
    let commands = ["\\i", "\\copy", "\\!", "\\set", "\\getenv"];
    // The server's: functions such as pg_read_file, and foreign tables.
    let server = [
        "pg_read_",
        "pg_ls_",
        "pg_stat_file",
        "lo_import",
        "foreign table",
        "foreign schema",
        "dblink",
    ];
    if commands.iter().chain(&server).any(|c| sql.contains(c)) {
        return true;
    }
    // COPY from a file or a program, not the rows that follow it.
    sql.split(';').any(|statement| {
        let words: Vec<&str> = statement.split_whitespace().collect();
        let from = |w: &[&str]| w[0] == "from" && (w[1].contains('\'') || w[1] == "program");
        words.contains(&"copy")
            && (words.windows(2).any(from) || words.iter().any(|w| w.starts_with("from'")))
    })
}

/// Whether a migration, in lower case, may write the time it runs at. A
/// column's default, or a function it only defines, does not.
fn writes_the_time(sql: &str) -> bool {
    let times = [
        "now()",
        "current_date",
        "current_time",
        "localtime",
        "_timestamp()",
        "timeofday",
        "'now'",
        "'today'",
        "'tomorrow'",
        "'yesterday'",
    ];
    let mut run = String::new();
    for line in sql.lines().filter(|l| !l.trim_start().starts_with("--")) {
        run.push_str(line);
        run.push('\n');
    }
    // The body of a function is between a pair of $$, as a DO block's is.
    let mut kept = String::new();
    for (i, part) in run.split("$$").enumerate() {
        let before = kept.rsplit(';').next().unwrap_or_default();
        let defined = before.contains("function") || before.contains("procedure");
        if i % 2 == 0 || !defined {
            kept.push_str(part);
        }
    }
    kept.split(';').any(|statement| {
        let start = statement.trim_start();
        let shapes = start.starts_with("create table") || start.starts_with("alter table");
        let defines = shapes && !statement.contains("select");
        !defines && times.iter().any(|time| statement.contains(time))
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
            assert!(reads_elsewhere(&sql.to_lowercase()), "{sql}");
        }
        for sql in [
            "CREATE TABLE copies (n int);",
            "COPY t (a) FROM stdin;\n1\n\\.\n",
            "\\restrict abc\nSELECT 1;",
            "INSERT INTO t SELECT a FROM u;",
        ] {
            assert!(!reads_elsewhere(&sql.to_lowercase()), "{sql}");
        }
    }

    #[test]
    fn a_migration_that_writes_the_time_is_told_apart() {
        for sql in [
            "INSERT INTO t VALUES (now() + interval '1 hour');",
            "CREATE TABLE t AS SELECT CURRENT_DATE AS day;",
            "DO $$ BEGIN UPDATE t SET at = now(); END $$;",
            "INSERT INTO t VALUES ('today');",
        ] {
            assert!(writes_the_time(&sql.to_lowercase()), "{sql}");
        }
        for sql in [
            "-- Orders.\nCREATE TABLE t (at timestamptz DEFAULT now());",
            "ALTER TABLE t ADD at timestamptz DEFAULT CURRENT_TIMESTAMP;",
            "CREATE FUNCTION touch() RETURNS trigger AS $$ BEGIN NEW.at = now(); \
             RETURN NEW; END $$ LANGUAGE plpgsql;",
            "INSERT INTO t VALUES ('2026-01-01');",
        ] {
            assert!(!writes_the_time(&sql.to_lowercase()), "{sql}");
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
        let kept = databases
            .slot(&from)
            .lock()
            .await
            .as_ref()
            .unwrap()
            .template
            .clone();
        std::fs::remove_dir_all(kept.dir()).unwrap();
        let pg = databases.serve(&from).await.unwrap();
        pg.query("cart", "SELECT n FROM t").await.unwrap();
        pg.stop().await.unwrap();
    }
}
