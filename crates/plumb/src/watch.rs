//! `plumb watch`: Plumb on the code as you write it.
//!
//! The build graph is hashed here, in the client, every interval. When a
//! hash moves, the changed targets and their dependents go to the daemon as
//! `build.run`, then, if they built, `test.run` with the affected selection.
//! Each is an ordinary run, so the daemon records it to the timeline and
//! anything that lists runs (`plumb query`, the live view) sees it.

use std::{path::PathBuf, time::Duration};

use plumb_build::driver::{Change, Driver, Watcher};
use plumb_protocol::protocol::Method;
use serde_json::json;

use crate::client::{Client, Failure};

/// Watches the repository at `root` until the daemon goes away, which is
/// the only way this returns.
pub async fn watch(client: &mut Client, root: PathBuf, interval: Duration) -> Result<u8, Failure> {
    let driver = Driver::for_repo(root.clone());
    let mut watcher = Watcher::new(&driver);
    let mut last_error: Option<String> = None;
    let watching = || {
        println!(
            "watching {} for changes (every {} ms)",
            root.display(),
            interval.as_millis()
        )
    };
    println!("plumb watch: building and testing {}", root.display());
    loop {
        // Hashing reads files and asks cargo and npm for their targets.
        match tokio::task::block_in_place(|| watcher.changes()) {
            Ok(None) => last_error = None,
            Ok(Some(change)) => {
                last_error = None;
                step(client, &change).await?;
                // Whatever the outcome, this content has had its run: wait
                // for the next edit rather than repeat it every interval.
                watcher.accept(change);
                watching();
            }
            // Often a file caught half-saved: say so once, and look again.
            Err(e) => {
                let message = e.to_string();
                if last_error.as_ref() != Some(&message) {
                    eprintln!("plumb: cannot read the build graph: {message}");
                    last_error = Some(message);
                }
            }
        }
        tokio::time::sleep(interval).await;
    }
}

/// Builds what changed, then runs the affected tests if it built.
async fn step(client: &mut Client, change: &Change) -> Result<(), Failure> {
    println!("changed: {}", change.changed.join(", "));
    let params = json!({ "targets": change.targets });
    let built = reported(crate::run(client, "build", Method::BuildRun, params).await)?;
    match built {
        0 => {
            let params = json!({ "selection": "affected" });
            reported(crate::run(client, "test", Method::TestRun, params).await)?;
        }
        crate::FAIL => println!("tests wait for a build that passes"),
        _ => println!("tests wait for the next change: the build could not tell"),
    }
    Ok(())
}

/// A daemon error ends the step, not the watch: print it and carry on. A
/// lost daemon ends the watch.
fn reported(result: Result<u8, Failure>) -> Result<u8, Failure> {
    match result {
        Err(failure @ Failure::Rpc(_)) => {
            eprintln!("{}", failure.report());
            Ok(failure.exit_code())
        }
        other => other,
    }
}
