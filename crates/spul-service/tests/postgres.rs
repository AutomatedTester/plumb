//! A slice's Postgres: a throwaway server with each database built from its
//! migrations. Skipped where Postgres is missing, or will not run because
//! the tests run as root, unless `SPUL_REQUIRE_POSTGRES` is `1`.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use spul_protocol::tool::ToolError;
use spul_service::{Databases, Postgres};

async fn server() -> Option<Postgres> {
    match Postgres::start().await {
        Ok(pg) => Some(pg),
        Err(e) => cannot_run(e),
    }
}

/// Nothing, once it is clear that this machine cannot run Postgres.
fn cannot_run(e: ToolError) -> Option<Postgres> {
    let why = e.to_string();
    if std::env::var("SPUL_REQUIRE_POSTGRES").as_deref() == Ok("1") {
        panic!("{why}");
    }
    let skipped = why.contains("no Postgres found") || why.contains("run as root");
    assert!(skipped, "{why}");
    eprintln!("skipped: {why}");
    None
}

fn write(dir: &Path, name: &str, sql: &str) {
    std::fs::write(dir.join(name), sql).unwrap();
}

#[tokio::test]
async fn a_database_is_built_from_its_migrations_in_name_order() {
    let Some(pg) = server().await else { return };
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "002_fill.sql",
        "INSERT INTO tiers VALUES (10), (20);",
    );
    write(
        dir.path(),
        "001_tiers.sql",
        "CREATE TABLE tiers (percent int);",
    );
    write(dir.path(), "notes.md", "not SQL");
    pg.create("pricing", dir.path()).await.unwrap();
    assert_eq!(
        pg.query("pricing", "SELECT sum(percent) FROM tiers")
            .await
            .unwrap(),
        "30"
    );
    assert!(
        pg.url("pricing").starts_with("postgres://"),
        "{}",
        pg.url("pricing")
    );
    assert!(
        pg.url("pricing").ends_with("/pricing"),
        "{}",
        pg.url("pricing")
    );

    // One row to a line, which psql ends its own way on Windows.
    assert_eq!(
        pg.query("pricing", "SELECT percent FROM tiers ORDER BY 1")
            .await
            .unwrap(),
        "10\n20"
    );

    // Created again, it is as its migrations leave it.
    pg.query("pricing", "INSERT INTO tiers VALUES (5)")
        .await
        .unwrap();
    pg.create("pricing", dir.path()).await.unwrap();
    assert_eq!(
        pg.query("pricing", "SELECT count(*) FROM tiers")
            .await
            .unwrap(),
        "2"
    );
    pg.stop().await.unwrap();
}

#[tokio::test]
async fn a_migration_that_fails_is_a_tool_error_naming_its_file() {
    let Some(pg) = server().await else { return };
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "001_bad.sql", "CREATE TABEL tiers ();");
    let error = pg
        .create("pricing", dir.path())
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("001_bad.sql") && error.contains("TABEL"),
        "{error}"
    );
    let missing = pg.create("cart", &dir.path().join("none")).await;
    let error = missing.unwrap_err().to_string();
    assert!(error.contains("cart") && error.contains("none"), "{error}");
    pg.stop().await.unwrap();
}

#[tokio::test]
async fn a_stopped_server_leaves_nothing_behind() {
    let Some(pg) = server().await else { return };
    let (dir, port) = (pg.dir().to_path_buf(), pg.port());
    assert!(dir.exists());
    pg.stop().await.unwrap();
    assert!(!dir.exists());
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
}

#[tokio::test]
async fn a_dropped_server_stops_cleanly() {
    let Some(pg) = server().await else { return };
    let (dir, port) = (pg.dir().to_path_buf(), pg.port());
    // The key of its shared memory, which a killed server leaves behind.
    let lock = std::fs::read_to_string(dir.join("data/postmaster.pid")).unwrap();
    let key = lock.lines().nth(6).unwrap_or_default();
    let key = key.split_whitespace().nth(1).map(str::to_owned);
    drop(pg);
    assert!(!dir.exists());
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    let left = std::fs::read_to_string("/proc/sysvipc/shm").unwrap_or_default();
    let ids = |l: &str| l.split_whitespace().nth(1).map(str::to_owned);
    assert!(
        key.is_none() || !left.lines().skip(1).any(|l| ids(l) == key),
        "{left}"
    );
}

/// What each database is built from.
fn migrations(name: &str, dir: &Path) -> BTreeMap<String, PathBuf> {
    BTreeMap::from([(name.to_owned(), dir.to_path_buf())])
}

/// A server with the databases of `from`, or `None` where it cannot run.
async fn serve(databases: &Databases, from: &BTreeMap<String, PathBuf>) -> Option<Postgres> {
    match databases.serve(from).await {
        Ok(pg) => Some(pg),
        Err(e) => cannot_run(e),
    }
}

#[tokio::test]
async fn servers_of_the_same_migrations_are_copies_that_share_nothing() {
    let databases = Databases::default();
    let dir = tempfile::tempdir().unwrap();
    // Applied twice, it would give two ids.
    write(
        dir.path(),
        "001_carts.sql",
        "CREATE TABLE carts (id uuid DEFAULT gen_random_uuid()); INSERT INTO carts DEFAULT VALUES;",
    );
    let from = migrations("cart", dir.path());
    let Some(one) = serve(&databases, &from).await else {
        return;
    };
    let ids = "SELECT string_agg(id::text, ' ') FROM carts";
    let built = one.query("cart", ids).await.unwrap();
    one.query("cart", "INSERT INTO carts DEFAULT VALUES; CREATE ROLE one")
        .await
        .unwrap();

    // While the first still runs.
    let two = databases.serve(&from).await.unwrap();
    assert_eq!(two.query("cart", ids).await.unwrap(), built);
    let roles = "SELECT count(*) FROM pg_roles WHERE rolname = 'one'";
    assert_eq!(two.query("cart", roles).await.unwrap(), "0");

    // A server outlives what it was copied from.
    drop(databases);
    one.stop().await.unwrap();
    assert_eq!(two.query("cart", ids).await.unwrap(), built);
    two.stop().await.unwrap();
}

#[tokio::test]
async fn an_edited_migration_is_applied_to_the_next_server() {
    let databases = Databases::default();
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "001_t.sql", "CREATE TABLE t AS SELECT 1 AS n;");
    let from = migrations("cart", dir.path());
    let Some(pg) = serve(&databases, &from).await else {
        return;
    };
    assert_eq!(pg.query("cart", "SELECT n FROM t").await.unwrap(), "1");
    pg.stop().await.unwrap();

    write(dir.path(), "001_t.sql", "CREATE TABLE t AS SELECT 2 AS n;");
    let pg = databases.serve(&from).await.unwrap();
    assert_eq!(pg.query("cart", "SELECT n FROM t").await.unwrap(), "2");
    pg.stop().await.unwrap();

    write(dir.path(), "002_t.sql", "UPDATE t SET n = 3;");
    let pg = databases.serve(&from).await.unwrap();
    assert_eq!(pg.query("cart", "SELECT n FROM t").await.unwrap(), "3");
    pg.stop().await.unwrap();
}

#[tokio::test]
async fn a_migration_that_reads_another_file_is_applied_each_time() {
    let databases = Databases::default();
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    write(other.path(), "seed.sql", "INSERT INTO t VALUES (1);");
    let seed = other.path().join("seed.sql");
    // psql reads a backslash in a file's name as an escape.
    let seed = seed.display().to_string().replace('\\', "/");
    let sql = format!("CREATE TABLE t (n int);\n\\i {seed}\n");
    write(dir.path(), "001_t.sql", &sql);
    let from = migrations("cart", dir.path());
    let Some(pg) = serve(&databases, &from).await else {
        return;
    };
    pg.stop().await.unwrap();

    write(other.path(), "seed.sql", "INSERT INTO t VALUES (2);");
    let pg = databases.serve(&from).await.unwrap();
    assert_eq!(pg.query("cart", "SELECT n FROM t").await.unwrap(), "2");
    pg.stop().await.unwrap();
}

#[tokio::test]
async fn a_time_a_migration_writes_is_when_its_own_server_was_built() {
    let databases = Databases::default();
    let dir = tempfile::tempdir().unwrap();
    let sql = "CREATE TABLE t (at timestamptz DEFAULT now()); INSERT INTO t VALUES (now());";
    write(dir.path(), "001_t.sql", sql);
    let from = migrations("cart", dir.path());
    let mut times = Vec::new();
    for _ in 0..2 {
        let Some(pg) = serve(&databases, &from).await else {
            return;
        };
        times.push(pg.query("cart", "SELECT at FROM t").await.unwrap());
        pg.stop().await.unwrap();
    }
    assert_ne!(times[0], times[1]);
}
