//! A slice's Postgres: a throwaway server with each database built from its
//! migrations. Skipped where Postgres is missing, or will not run because
//! the tests run as root, unless `PLUMB_REQUIRE_POSTGRES` is `1`.

use std::path::Path;

use plumb_service::Postgres;

async fn server() -> Option<Postgres> {
    match Postgres::start().await {
        Ok(pg) => Some(pg),
        Err(e) if std::env::var("PLUMB_REQUIRE_POSTGRES").as_deref() == Ok("1") => panic!("{e}"),
        Err(e) => {
            let why = e.to_string();
            let cannot_run = why.contains("no Postgres found") || why.contains("run as root");
            assert!(cannot_run, "{why}");
            eprintln!("skipped: {why}");
            None
        }
    }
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
