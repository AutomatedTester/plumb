//! The virtual clock through the wired engine: `plumb.toml`'s `[world]`
//! table turns it on, `clock.advance` and `clock.now` move and read it, and
//! the run records where it started and every move. Real Chrome, over
//! WebDriver BiDi only, through Plumb's own driver.
//!
//! These need chromedriver and a Chrome of the same major version
//! (`PLUMB_CHROMEDRIVER`, `PLUMB_CHROME`, `PLUMB_CHROME_ARGS`). Without them
//! a test says so and passes, unless `PLUMB_REQUIRE_BROWSER` is set, as in CI.

use std::time::Duration;

use plumb_browser::chromium::LaunchOptions;
use plumb_build::driver::Driver;
use plumb_daemon::{Daemon, Dispatch};
use plumb_engine::Wired;
use plumb_protocol::{
    protocol::{ErrorKind, Method},
    timeline::RunOutcome,
};
use serde_json::{json, Value};

/// `2026-01-01T09:00:00Z` as a `Date.now` value.
const START_MS: u64 = 1_767_258_000_000;

const WORLD: &str = r#"
[world]
clock = { start = "2026-01-01T09:00:00Z" }
seed = 7
"#;

/// A page that says when it loaded and what its first random number was,
/// and half a minute later says the time again.
const PAGE: &str = r#"<script>
function say(text) {
  const p = document.createElement('p');
  p.textContent = text;
  document.body.append(p);
}
addEventListener('DOMContentLoaded', () => {
  say('Loaded ' + Date.now());
  say('Random ' + Math.random());
  setTimeout(() => say('Later ' + Date.now()), 30000);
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
            "PLUMB_REQUIRE_BROWSER is set but no chromedriver was found"
        );
        eprintln!("skipped: no chromedriver (set PLUMB_CHROMEDRIVER)");
    }
    options
}

struct Client {
    daemon: Daemon,
    _dir: tempfile::TempDir,
}

impl Client {
    /// An engine for a repository whose `plumb.toml` is `toml`, if any.
    fn new(toml: Option<&str>, options: Option<LaunchOptions>) -> Client {
        let dir = tempfile::tempdir().unwrap();
        if let Some(toml) = toml {
            std::fs::write(dir.path().join("plumb.toml"), toml).unwrap();
        }
        let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
            .unwrap()
            .with_browser(options);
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

    /// The names of the page's text nodes that start with `prefix`.
    async fn texts(&self, session: &str, prefix: &str) -> Vec<String> {
        let tree = self.ok(Method::TreeGet, json!({"session": session})).await;
        let mut out = Vec::new();
        collect(&tree, prefix, &mut out);
        out
    }

    /// The run's clock events, whole: `t` and `body`.
    async fn clock_events(&self, run: &str) -> Vec<Value> {
        let events = self
            .ok(
                Method::TimelineQuery,
                json!({"run": run, "streams": ["clock"]}),
            )
            .await;
        events["events"].as_array().unwrap().clone()
    }

    fn run(&self, run: &str) -> plumb_protocol::timeline::Run {
        plumb_timeline::Store::open(self._dir.path().join("timelines"))
            .unwrap()
            .run_info(run)
            .unwrap()
    }
}

fn collect(node: &Value, prefix: &str, out: &mut Vec<String>) {
    match node {
        Value::Object(map) => {
            if let Some(Value::String(name)) = map.get("name") {
                if name.starts_with(prefix) && !out.contains(name) {
                    out.push(name.clone());
                }
            }
            map.values().for_each(|v| collect(v, prefix, out));
        }
        Value::Array(items) => items.iter().for_each(|v| collect(v, prefix, out)),
        _ => {}
    }
}

#[tokio::test]
async fn a_world_clock_starts_where_it_says_and_moves_only_when_advanced() {
    let Some(options) = browser() else { return };
    let c = Client::new(Some(WORLD), Some(options));
    let new = c.ok(Method::SessionNew, json!({})).await;
    let (s, run) = (
        new["session"].as_str().unwrap(),
        new["run"].as_str().unwrap(),
    );

    c.ok(Method::AppOpen, json!({"session": s, "url": url(PAGE)}))
        .await;
    assert_eq!(c.texts(s, "Loaded ").await, [format!("Loaded {START_MS}")]);
    // The first number seed 7 gives (probe/web's seededRandom).
    assert_eq!(c.texts(s, "Random ").await, ["Random 0.2338277214186818"]);

    let now = c.ok(Method::ClockNow, json!({"session": s})).await;
    assert_eq!(now["mode"], "virtual", "{now}");
    assert_eq!(now["t"], 0, "{now}");
    assert_eq!(now["wall_ms"].as_f64(), Some(START_MS as f64), "{now}");
    assert_eq!(now["pending"], 1, "{now}");
    assert_eq!(now["next_due"], 30_000_000_000u64, "{now}");

    // Half a minute passes in the page at once.
    let moved = c
        .ok(Method::ClockAdvance, json!({"session": s, "ms": 30000}))
        .await;
    assert_eq!(moved["from"], 0, "{moved}");
    assert_eq!(moved["to"], 30_000_000_000u64, "{moved}");
    // The page's timer, and whatever the probes' own frames ran after it.
    assert!(moved["fired"].as_u64().unwrap() >= 1, "{moved}");
    assert_eq!(moved["pending"], 0, "{moved}");
    assert_eq!(
        c.texts(s, "Later ").await,
        [format!("Later {}", START_MS + 30_000)]
    );

    // A page loaded after the move starts where the clock is, with the
    // same random numbers: each document is seeded afresh.
    c.ok(Method::AppOpen, json!({"session": s, "url": url(PAGE)}))
        .await;
    assert_eq!(
        c.texts(s, "Loaded ").await,
        [format!("Loaded {}", START_MS + 30_000)]
    );
    assert_eq!(c.texts(s, "Random ").await, ["Random 0.2338277214186818"]);

    // That page's own timer is next; moving to it moves the clock again,
    // and a page loaded after that starts there.
    let now = c.ok(Method::ClockNow, json!({"session": s})).await;
    assert_eq!(now["next_due"], 60_000_000_000u64, "{now}");
    let next = c
        .ok(
            Method::ClockAdvance,
            json!({"session": s, "to": "next_timer"}),
        )
        .await;
    assert_eq!(next["from"], 30_000_000_000u64, "{next}");
    assert_eq!(next["to"], 60_000_000_000u64, "{next}");
    c.ok(Method::AppOpen, json!({"session": s, "url": url(PAGE)}))
        .await;
    assert_eq!(
        c.texts(s, "Loaded ").await,
        [format!("Loaded {}", START_MS + 60_000)]
    );

    c.ok(Method::SessionEnd, json!({"session": s})).await;
    let clock = c.clock_events(run).await;
    assert_eq!(
        clock[0]["body"],
        json!({"kind": "start", "mode": "virtual", "wall": "2026-01-01T09:00:00Z", "seed": 7}),
        "{clock:?}"
    );
    // Events are timed on the virtual clock: where it stood.
    assert_eq!(clock[0]["t"], 0, "{clock:?}");
    let advances: Vec<(&Value, &Value, &Value)> = clock
        .iter()
        .filter(|e| e["body"]["kind"] == "advance")
        .map(|e| (&e["t"], &e["body"]["to"], &e["body"]["fired"]))
        .collect();
    let (at_30, at_60) = (json!(30_000_000_000u64), json!(60_000_000_000u64));
    assert_eq!(
        advances,
        [
            (&at_30, &at_30, &moved["fired"]),
            (&at_60, &at_60, &next["fired"])
        ],
        "{clock:?}"
    );
    let record = c.run(run);
    assert!(
        !record.nondeterminism.iter().any(|n| n == "wall-clock"),
        "{:?}",
        record.nondeterminism
    );
}

#[tokio::test]
async fn a_world_with_a_real_clock_says_so_and_cannot_be_moved() {
    let Some(options) = browser() else { return };
    let c = Client::new(
        Some("[world]\nclock = { mode = \"real\" }\n"),
        Some(options),
    );
    let new = c.ok(Method::SessionNew, json!({})).await;
    let (s, run) = (
        new["session"].as_str().unwrap(),
        new["run"].as_str().unwrap(),
    );
    let now = c.ok(Method::ClockNow, json!({"session": s})).await;
    assert_eq!(now["mode"], "real", "{now}");
    let err = c
        .call(Method::ClockAdvance, json!({"session": s, "ms": 1000}))
        .await
        .unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::InvalidParams, "{err:?}");
    c.ok(Method::SessionEnd, json!({"session": s})).await;
    let clock = c.clock_events(run).await;
    assert_eq!(clock.len(), 1, "{clock:?}");
    assert_eq!(clock[0]["body"]["kind"], "start", "{clock:?}");
    assert_eq!(clock[0]["body"]["mode"], "real", "{clock:?}");
    assert!(clock[0]["body"].get("seed").is_none(), "{clock:?}");
}

#[tokio::test]
async fn without_a_world_the_clock_is_real_and_cannot_be_moved() {
    let Some(options) = browser() else { return };
    let c = Client::new(None, Some(options));
    let new = c.ok(Method::SessionNew, json!({})).await;
    let (s, run) = (
        new["session"].as_str().unwrap(),
        new["run"].as_str().unwrap(),
    );
    c.ok(Method::AppOpen, json!({"session": s, "url": url(PAGE)}))
        .await;
    let loaded = c.texts(s, "Loaded ").await;
    let ms: u64 = loaded[0]["Loaded ".len()..].parse().unwrap();
    assert!(ms > START_MS, "the page's clock is not real: {loaded:?}");

    let now = c.ok(Method::ClockNow, json!({"session": s})).await;
    assert_eq!(now["mode"], "real", "{now}");
    assert!(now["wall_ms"].as_f64().unwrap() >= ms as f64, "{now}");
    assert!(now.get("next_due").is_none(), "{now}");

    let err = c
        .call(Method::ClockAdvance, json!({"session": s, "ms": 1000}))
        .await
        .unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::InvalidParams, "{err:?}");

    c.ok(Method::SessionEnd, json!({"session": s})).await;
    assert_eq!(c.clock_events(run).await, Vec::<Value>::new());
    let record = c.run(run);
    // Asking a real clock to move is the caller's mistake, not the app's.
    assert_eq!(record.outcome, RunOutcome::Pass);
}

#[test]
fn a_world_clock_that_does_not_parse_stops_the_engine() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("plumb.toml"),
        "[world]\nclock = { start = \"next Tuesday\" }\n",
    )
    .unwrap();
    let Err(err) = Wired::new(Driver::new(dir.path()), dir.path().join("timelines")) else {
        panic!("an engine started with a clock that starts next Tuesday");
    };
    assert!(err.to_string().contains("next Tuesday"), "{err}");
}

#[tokio::test]
async fn a_test_runs_on_the_clock_its_overrides_declare() {
    let Some(options) = browser() else { return };
    let world = format!(
        "{WORLD}\n[[world.overrides]]\ntests = \"@x/a::slow *\"\nclock = {{ start = \"2026-06-01T00:00:00Z\" }}\n\
         \n[[world.overrides]]\ntests = \"@x/a::real *\"\nclock = {{ mode = \"real\" }}\n"
    );
    let c = Client::new(Some(&world), Some(options));
    let start = |test: &str| {
        let test = test.to_string();
        let c = &c;
        async move {
            let new = c.ok(Method::SessionNew, json!({"test": test})).await;
            let s = new["session"].as_str().unwrap().to_string();
            c.ok(
                Method::AppOpen,
                json!({"session": s, "url": url("<p>Hi</p>")}),
            )
            .await;
            let now = c.ok(Method::ClockNow, json!({"session": s})).await;
            c.ok(Method::SessionEnd, json!({"session": s})).await;
            now
        }
    };
    // Its override moves the start; the rest of [world] still holds.
    let slow = start("@x/a::slow sync").await;
    assert_eq!(slow["mode"], "virtual", "{slow}");
    assert_eq!(
        slow["wall_ms"].as_f64(),
        Some(1_780_272_000_000.0),
        "{slow}"
    );
    // An override can turn the virtual clock off for its tests.
    let real = start("@x/a::real time").await;
    assert_eq!(real["mode"], "real", "{real}");
    // A test no override names runs on [world]'s own clock.
    let other = start("@x/a::other").await;
    assert_eq!(other["wall_ms"].as_f64(), Some(START_MS as f64), "{other}");
}

#[test]
fn an_override_clock_that_does_not_parse_stops_the_engine() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("plumb.toml"),
        "[world]\n[[world.overrides]]\ntests = \"*\"\nclock = { start = \"next Tuesday\" }\n",
    )
    .unwrap();
    let Err(err) = Wired::new(Driver::new(dir.path()), dir.path().join("timelines")) else {
        panic!("an engine started with an override clock that starts next Tuesday");
    };
    assert!(err.to_string().contains("next Tuesday"), "{err}");
}

#[test]
fn a_real_clock_start_that_does_not_parse_stops_the_engine_when_an_override_could_use_it() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("plumb.toml"),
        "[world]\nclock = { mode = \"real\", start = \"next Tuesday\" }\n\
         [[world.overrides]]\ntests = \"*\"\nclock = { mode = \"virtual\" }\n",
    )
    .unwrap();
    let Err(err) = Wired::new(Driver::new(dir.path()), dir.path().join("timelines")) else {
        panic!("an engine started with a clock an override starts next Tuesday");
    };
    assert!(err.to_string().contains("next Tuesday"), "{err}");
}
