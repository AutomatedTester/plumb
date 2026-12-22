//! A daemon that serves a copy of the repository, for the promoted tests
//! that run in it: one that serves the repository would show them the code
//! as it is, not as it was made wrong in the copy.

use std::sync::Arc;

use plumb_browser::browser::LaunchOptions;
use plumb_build::driver::Driver;
use plumb_daemon::Daemon;
use plumb_gaps::{copy::Copy, Opened};
use plumb_protocol::{
    protocol::Capability,
    tool::{ToolError, ToolResult},
};
use plumb_timeline::Store;
use tokio::{net::TcpListener, runtime::Runtime};

use crate::{snapshots, world, Wired};

/// Variables that name code for a service to load. A slice's services are
/// given the environment as it is.
const CODE: [&str; 4] = ["PYTHONPATH", "NODE_PATH", "NODE_OPTIONS", "CLASSPATH"];

/// What the daemon that serves a copy takes from the engine it is made by.
pub(crate) struct Beside<'a> {
    pub store: &'a Store,
    pub browser: Option<LaunchOptions>,
    /// The most a session on it may be granted.
    pub ceiling: &'a [Capability],
}

impl Beside<'_> {
    /// A driver for `copy`, and the daemon its promoted tests run on.
    pub(crate) fn open(&self, driver: &Driver, copy: &Copy) -> Opened {
        let serving = self.serve(driver, copy).unwrap_or_else(|e| {
            eprintln!("plumb: no daemon for the copy of the repository: {e}");
            None
        });
        let url = serving.as_ref().map(|s| s.url.as_str());
        Opened {
            driver: driver.for_copy(copy.root(), copy.places(), url),
            beside: serving.map(|s| Box::new(s) as _),
        }
    }

    /// `None` when what it serves could be the original.
    fn serve(&self, driver: &Driver, copy: &Copy) -> ToolResult<Option<Serving>> {
        let root = copy.root();
        let driver = driver.for_daemon_of_copy(root, copy.places());
        if world::services(root)?.services.is_some() && CODE.iter().any(|v| driver.leads_from(v)) {
            return Ok(None);
        }
        let engine = Wired::new(driver, root.join("target/plumb/timelines"))?
            .with_browser(self.browser.clone())
            .keeping_browsers_warm();
        snapshots::carry(self.store, &engine.store);
        let daemon = Arc::new(Daemon::new(engine).with_ceiling(self.ceiling.to_vec()));
        let failed = |e: std::io::Error| ToolError::Internal(format!("cannot start one: {e}"));
        // Its own: the caller blocks a thread of the one it is on.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(failed)?;
        let listener = runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .map_err(failed)?;
        let url = format!("ws://{}", listener.local_addr().map_err(failed)?);
        runtime.spawn(plumb_daemon::serve(listener, daemon.clone()));
        Ok(Some(Serving {
            url,
            daemon,
            runtime,
        }))
    }
}

/// A daemon that runs until this is dropped, off the async threads.
struct Serving {
    url: String,
    daemon: Arc<Daemon>,
    runtime: Runtime,
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.runtime.block_on(self.daemon.shutdown());
    }
}
