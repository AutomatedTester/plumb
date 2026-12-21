//! The device `plumb.toml`'s `[world]` declares, through the wired engine:
//! each session runs in a user context of its own, with the locale, time
//! zone and viewport its test's world gives. Real Chrome or Firefox, over
//! WebDriver BiDi only, through Plumb's own driver.
//!
//! These need a browser (`PLUMB_BROWSER` and its variables). Without one a
//! test says so and passes, unless `PLUMB_REQUIRE_BROWSER` is set, as in CI.

use std::time::Duration;

use plumb_browser::chromium::LaunchOptions;
use plumb_build::driver::Driver;
use plumb_daemon::{Daemon, Dispatch};
use plumb_engine::Wired;
use plumb_protocol::protocol::Method;
use serde_json::{json, Value};

const WORLD: &str = r#"
[world]
clock = { mode = "real" }
device = { locale = "fr-FR", timezone = "Asia/Tokyo", viewport = { width = 500, height = 400 } }

[[world.overrides]]
tests = "@plumb/e2e::mobile *"
device = { locale = "de-DE", viewport = { width = 390, height = 300 } }
"#;

/// A page that says what device it runs on.
const PAGE: &str = r#"<script>
addEventListener('DOMContentLoaded', () => {
  for (const text of [
    'Locale ' + navigator.language,
    'Zone ' + Intl.DateTimeFormat().resolvedOptions().timeZone,
    'Width ' + innerWidth,
    'Height ' + innerHeight,
  ]) {
    const p = document.createElement('p');
    p.textContent = text;
    document.body.append(p);
  }
});
</script>"#;

fn url(html: &str) -> String {
    let mut out = String::from("data:text/html;charset=utf-8,");
    for b in html.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn browser() -> Option<LaunchOptions> {
    let options = LaunchOptions::from_env();
    if options.is_none() {
        assert!(
            std::env::var_os("PLUMB_REQUIRE_BROWSER").is_none(),
            "PLUMB_REQUIRE_BROWSER is set but no browser was found"
        );
        eprintln!("skipped: no browser (set PLUMB_BROWSER and its variables)");
    }
    options
}

struct Client {
    daemon: Daemon,
    _dir: tempfile::TempDir,
}

impl Client {
    fn new(toml: &str, options: LaunchOptions) -> Client {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("plumb.toml"), toml).unwrap();
        let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
            .unwrap()
            .with_browser(Some(options));
        Client {
            daemon: Daemon::new(engine),
            _dir: dir,
        }
    }

    async fn call(
        &self,
        method: Method,
        params: Value,
    ) -> Result<Value, plumb_protocol::protocol::Error> {
        tokio::time::timeout(Duration::from_secs(60), self.daemon.call(method, params))
            .await
            .expect("timed out")
    }

    async fn ok(&self, method: Method, params: Value) -> Value {
        self.call(method, params.clone())
            .await
            .unwrap_or_else(|e| panic!("{} {params}: {e:?}", method.as_str()))
    }

    /// What the page says about its device, in a session for `test`.
    async fn device(&self, test: Option<&str>) -> Vec<String> {
        let params = match test {
            Some(test) => json!({"test": test}),
            None => json!({}),
        };
        let new = self.ok(Method::SessionNew, params).await;
        let s = new["session"].as_str().unwrap();
        self.ok(Method::AppOpen, json!({"session": s, "url": url(PAGE)}))
            .await;
        let tree = self.ok(Method::TreeGet, json!({"session": s})).await;
        self.ok(Method::SessionEnd, json!({"session": s})).await;
        let mut out = Vec::new();
        collect(&tree, &mut out);
        out
    }
}

fn collect(node: &Value, out: &mut Vec<String>) {
    match node {
        Value::Object(map) => {
            if let Some(Value::String(name)) = map.get("name") {
                let said = ["Locale ", "Zone ", "Width ", "Height "]
                    .iter()
                    .any(|p| name.starts_with(p));
                if said && !out.contains(name) {
                    out.push(name.clone());
                }
            }
            map.values().for_each(|v| collect(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| collect(v, out)),
        _ => {}
    }
}

#[tokio::test]
async fn a_session_runs_on_the_device_its_world_declares() {
    let Some(options) = browser() else { return };
    let c = Client::new(WORLD, options);
    assert_eq!(
        c.device(None).await,
        ["Locale fr-FR", "Zone Asia/Tokyo", "Width 500", "Height 400"]
    );
    assert_eq!(
        c.device(Some("@plumb/e2e::shows a failed run")).await,
        ["Locale fr-FR", "Zone Asia/Tokyo", "Width 500", "Height 400"]
    );
}

#[tokio::test]
async fn a_tests_override_changes_its_device_field_by_field() {
    let Some(options) = browser() else { return };
    let c = Client::new(WORLD, options);
    assert_eq!(
        c.device(Some("@plumb/e2e::mobile menu opens")).await,
        ["Locale de-DE", "Zone Asia/Tokyo", "Width 390", "Height 300"]
    );
}

#[tokio::test]
async fn a_device_the_browser_refuses_is_a_tool_error_naming_it() {
    let Some(options) = browser() else { return };
    let c = Client::new(
        "[world]\ndevice = { timezone = \"Nowhere/Atlantis\" }\n",
        options,
    );
    let err = c.call(Method::SessionNew, json!({})).await.unwrap_err();
    assert_eq!(
        err.data.kind,
        plumb_protocol::protocol::ErrorKind::ToolError,
        "{err:?}"
    );
    assert!(err.message.contains("Nowhere/Atlantis"), "{err:?}");
    // A session that could not start leaves no run behind.
    let runs = plumb_timeline::Store::open(c._dir.path().join("timelines"))
        .unwrap()
        .runs()
        .unwrap();
    assert!(runs.is_empty(), "{runs:?}");
}
