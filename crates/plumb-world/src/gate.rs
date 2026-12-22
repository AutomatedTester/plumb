//! Which part of a gated world answers a request (spec/world.md,
//! "Answering a request"): a fixture, then a pass-through host, then the
//! test's tape, and otherwise nothing, so the request is refused.

use plumb_protocol::world::{Fixture, NetworkMode, RequestMatch, Tape, World};

use crate::{glob, host::HostPattern, WorldError};

/// Whether the test replays its tape or records a new one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Answer from fixtures, pass-through hosts and the tape; refuse the rest.
    Replay,
    /// Answer from fixtures and pass-through hosts; send the rest to the
    /// real network and write it to the tape.
    Record,
}

/// What answers one request.
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    /// The fixture of this name.
    Fixture { name: String, fixture: Fixture },
    /// The real network, because the pattern `host` names its host. Never
    /// taped.
    PassThrough { host: String },
    /// The tape's entry at this index.
    Tape { entry: usize },
    /// The real network, and the exchange goes on the tape (record mode).
    Record,
    /// Nothing declared answers it: the test fails with its name.
    Refused,
    /// The world is open (`network = "open"`): the real network answers,
    /// as with no `[world]` table, and nothing is taped.
    Open,
}

/// One test's gate: its world's fixtures, pass-through hosts and polls,
/// and in replay its tape, with the entries already used.
#[derive(Debug, Clone)]
pub struct Gate {
    mode: Mode,
    open: bool,
    fixtures: Vec<(String, Fixture)>,
    pass_through: Vec<HostPattern>,
    polls: Vec<RequestMatch>,
    tape: Vec<(String, String)>,
    used: Vec<bool>,
    /// The app's origin, once the session has opened it.
    app: Option<String>,
}

impl Gate {
    /// The gate for a test whose world (after overrides) is `world`. In
    /// replay, `tape` is the test's tape, or `None` when it has none.
    pub fn new(world: &World, mode: Mode, tape: Option<&Tape>) -> Result<Self, WorldError> {
        let pass_through = world
            .pass_through
            .iter()
            .flatten()
            .map(|h| HostPattern::parse(h))
            .collect::<Result<_, _>>()?;
        let tape: Vec<_> = match (mode, tape) {
            (Mode::Replay, Some(t)) => t
                .entries
                .iter()
                .map(|e| (e.request.method.clone(), e.request.url.clone()))
                .collect(),
            _ => Vec::new(),
        };
        Ok(Self {
            mode,
            open: world.network == Some(NetworkMode::Open),
            fixtures: world
                .fixtures
                .iter()
                .flatten()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            pass_through,
            polls: world.polls.clone().unwrap_or_default(),
            used: vec![false; tape.len()],
            tape,
            app: None,
        })
    }

    /// Sets the app's origin, from the URL the session opens the app at:
    /// tape entries under `{app}` answer requests to it.
    pub fn set_app_origin(&mut self, origin: &str) {
        self.app = Some(origin.to_owned());
    }

    /// Adds a fixture, or replaces the one of the same name: it answers
    /// the requests decided after this, as any of the world's fixtures
    /// does.
    pub fn add_fixture(&mut self, name: String, fixture: Fixture) {
        match self.fixtures.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = fixture,
            None => self.fixtures.push((name, fixture)),
        }
    }

    /// The app's origin, once set.
    pub fn app_origin(&self) -> Option<&str> {
        self.app.as_deref()
    }

    /// Whether the world is open (`network = "open"`): nothing is taped.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Decides what answers a request, and in replay marks the tape entry
    /// it uses as used.
    pub fn decide(&mut self, method: &str, url: &str) -> Result<Decision, WorldError> {
        if self.open {
            return Ok(Decision::Open);
        }
        // 1. The most specific fixture that fits; a tie is the author's to fix.
        let mut best: Vec<&(String, Fixture)> = Vec::new();
        let mut best_score = 0;
        for f in self
            .fixtures
            .iter()
            .filter(|(_, f)| fits(&f.matches, method, url))
        {
            let score = glob::specificity(&f.1.matches.url);
            if best.is_empty() || score > best_score {
                best = vec![f];
                best_score = score;
            } else if score == best_score {
                best.push(f);
            }
        }
        match best.as_slice() {
            [] => {}
            [(name, fixture)] => {
                return Ok(Decision::Fixture {
                    name: name.clone(),
                    fixture: fixture.clone(),
                })
            }
            tied => {
                return Err(WorldError::FixtureTie {
                    fixtures: tied.iter().map(|(n, _)| n.clone()).collect(),
                    method: method.to_owned(),
                    url: url.to_owned(),
                })
            }
        }
        // 2. A pass-through host.
        if let Some(h) = self.pass_through.iter().find(|h| h.matches(url)) {
            return Ok(Decision::PassThrough {
                host: h.text.clone(),
            });
        }
        if self.mode == Mode::Record {
            return Ok(Decision::Record);
        }
        // 3. The first unused tape entry with the same method and URL.
        // An entry names the app as `{app}`; one taped before the app
        // was opened, or before tapes wrote `{app}`, names it as it was.
        let taped = crate::tape::to_taped(url, self.app.as_deref());
        let found = self.tape.iter().enumerate().position(|(i, (m, u))| {
            !self.used[i] && m.eq_ignore_ascii_case(method) && (*u == taped || u == url)
        });
        Ok(match found {
            Some(entry) => {
                self.used[entry] = true;
                Decision::Tape { entry }
            }
            // 4. Nothing declared answers it.
            None => Decision::Refused,
        })
    }

    /// Whether a request is a declared poll: periodic work that settling
    /// does not wait for.
    pub fn is_poll(&self, method: &str, url: &str) -> bool {
        self.polls.iter().any(|m| fits(m, method, url))
    }
}

/// Whether a request fits a `match`: the method without regard to case,
/// when given, and the URL glob over the whole URL.
pub fn fits(m: &RequestMatch, method: &str, url: &str) -> bool {
    m.method
        .as_deref()
        .map_or(true, |want| want.eq_ignore_ascii_case(method))
        && glob::matches(&m.url, url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use plumb_protocol::world::{FixtureResponse, TapeEntry, TapeRequest, TapeResponse};
    use std::collections::BTreeMap;

    fn fixture(method: Option<&str>, url: &str) -> Fixture {
        Fixture {
            matches: RequestMatch {
                method: method.map(Into::into),
                url: url.into(),
            },
            response: FixtureResponse::default(),
        }
    }

    fn world() -> World {
        World {
            fixtures: Some(BTreeMap::from([
                (
                    "index".into(),
                    fixture(Some("get"), "http://127.0.0.1:*/timelines/index.json"),
                ),
                ("any-local".into(), fixture(None, "http://127.0.0.1:*")),
                ("blobs".into(), fixture(None, "http://127.0.0.1:*/blobs/*")),
            ])),
            pass_through: Some(vec!["fonts.test".into(), "*.cdn.test".into()]),
            polls: Some(vec![RequestMatch {
                method: Some("GET".into()),
                url: "http://127.0.0.1:*/timelines/*/events.json?from=*".into(),
            }]),
            ..Default::default()
        }
    }

    fn entry(method: &str, url: &str) -> TapeEntry {
        TapeEntry {
            request: TapeRequest {
                method: method.into(),
                url: url.into(),
                headers: None,
                body: None,
                encoding: None,
            },
            response: TapeResponse {
                status: 200,
                headers: None,
                body: None,
                encoding: None,
            },
            provenance: None,
        }
    }

    fn tape(entries: Vec<TapeEntry>) -> Tape {
        Tape {
            version: 1,
            test: "t".into(),
            recorded_at: "2026-12-20T15:00:00Z".into(),
            entries,
        }
    }

    fn fixture_name(d: Decision) -> String {
        match d {
            Decision::Fixture { name, .. } => name,
            other => panic!("expected a fixture, got {other:?}"),
        }
    }

    #[test]
    fn the_most_specific_fixture_wins() {
        let mut gate = Gate::new(&world(), Mode::Replay, None).unwrap();
        let d = gate.decide("GET", "http://127.0.0.1:7778/timelines/index.json");
        assert_eq!(fixture_name(d.unwrap()), "index");
        let d = gate.decide("GET", "http://127.0.0.1:7778/blobs/sha256:ab");
        assert_eq!(fixture_name(d.unwrap()), "blobs");
        let d = gate.decide("POST", "http://127.0.0.1:7778/timelines/index.json");
        assert_eq!(fixture_name(d.unwrap()), "any-local");
    }

    #[test]
    fn methods_compare_without_regard_to_case() {
        let mut gate = Gate::new(&world(), Mode::Replay, None).unwrap();
        let d = gate.decide("Get", "http://127.0.0.1:1/timelines/index.json");
        assert_eq!(fixture_name(d.unwrap()), "index");
    }

    #[test]
    fn an_equal_tie_is_a_tool_error() {
        let mut w = world();
        let fixtures = w.fixtures.as_mut().unwrap();
        fixtures.insert("x".into(), fixture(None, "https://a.test/*/b"));
        fixtures.insert("y".into(), fixture(None, "https://a.test/a/*"));
        let mut gate = Gate::new(&w, Mode::Replay, None).unwrap();
        assert_eq!(
            gate.decide("GET", "https://a.test/a/b"),
            Err(WorldError::FixtureTie {
                fixtures: vec!["x".into(), "y".into()],
                method: "GET".into(),
                url: "https://a.test/a/b".into(),
            })
        );
    }

    #[test]
    fn a_fixture_beats_a_pass_through_host_which_beats_the_tape() {
        let mut w = world();
        w.fixtures
            .as_mut()
            .unwrap()
            .insert("font".into(), fixture(None, "https://fonts.test/a.woff2"));
        let t = tape(vec![entry("GET", "https://fonts.test/b.woff2")]);
        let mut gate = Gate::new(&w, Mode::Replay, Some(&t)).unwrap();
        assert_eq!(
            fixture_name(gate.decide("GET", "https://fonts.test/a.woff2").unwrap()),
            "font"
        );
        assert_eq!(
            gate.decide("GET", "https://fonts.test/b.woff2"),
            Ok(Decision::PassThrough {
                host: "fonts.test".into()
            })
        );
        assert_eq!(
            gate.decide("GET", "https://img.cdn.test/x.png"),
            Ok(Decision::PassThrough {
                host: "*.cdn.test".into()
            })
        );
    }

    #[test]
    fn the_tape_answers_in_order_and_each_entry_once() {
        let t = tape(vec![
            entry("GET", "https://api.test/runs"),
            entry("POST", "https://api.test/runs"),
            entry("GET", "https://api.test/runs"),
        ]);
        let mut gate = Gate::new(&world(), Mode::Replay, Some(&t)).unwrap();
        let mut next = |m: &str| gate.decide(m, "https://api.test/runs").unwrap();
        assert_eq!(next("GET"), Decision::Tape { entry: 0 });
        assert_eq!(next("GET"), Decision::Tape { entry: 2 });
        assert_eq!(next("GET"), Decision::Refused);
        assert_eq!(next("post"), Decision::Tape { entry: 1 });
        assert_eq!(next("POST"), Decision::Refused);
    }

    #[test]
    fn the_tape_answers_the_apps_origin_whatever_its_port() {
        let t = tape(vec![
            entry("GET", "{app}/api"),
            entry("GET", "https://api.test/runs"),
        ]);
        let mut gate = Gate::new(&world(), Mode::Replay, Some(&t)).unwrap();
        // Before the app is opened, `{app}` stands for nothing.
        assert_eq!(
            gate.decide("GET", "http://app.test:5/api"),
            Ok(Decision::Refused)
        );
        gate.set_app_origin("http://app.test:5");
        assert_eq!(
            gate.decide("GET", "http://app.test:5/api"),
            Ok(Decision::Tape { entry: 0 })
        );
        assert_eq!(
            gate.decide("GET", "https://api.test/runs"),
            Ok(Decision::Tape { entry: 1 })
        );
        // An entry taped with the app's URL as it was still answers it.
        let t = tape(vec![entry("GET", "http://app.test:5/old")]);
        let mut gate = Gate::new(&world(), Mode::Replay, Some(&t)).unwrap();
        gate.set_app_origin("http://app.test:5");
        assert_eq!(
            gate.decide("GET", "http://app.test:5/old"),
            Ok(Decision::Tape { entry: 0 })
        );
    }

    #[test]
    fn without_a_tape_an_undeclared_request_is_refused() {
        let mut gate = Gate::new(&world(), Mode::Replay, None).unwrap();
        assert_eq!(
            gate.decide("GET", "https://api.test/runs"),
            Ok(Decision::Refused)
        );
        assert_eq!(
            gate.decide("GET", "data:text/plain,hi"),
            Ok(Decision::Refused)
        );
    }

    #[test]
    fn record_mode_sends_what_no_fixture_or_host_answers_to_the_tape() {
        let t = tape(vec![entry("GET", "https://api.test/runs")]);
        let mut gate = Gate::new(&world(), Mode::Record, Some(&t)).unwrap();
        assert_eq!(
            gate.decide("GET", "https://api.test/runs"),
            Ok(Decision::Record)
        );
        assert_eq!(
            gate.decide("GET", "https://fonts.test/a"),
            Ok(Decision::PassThrough {
                host: "fonts.test".into()
            })
        );
        assert_eq!(
            fixture_name(gate.decide("GET", "http://127.0.0.1:1/x").unwrap()),
            "any-local"
        );
    }

    #[test]
    fn a_bad_pass_through_host_is_a_tool_error() {
        let mut w = world();
        w.pass_through = Some(vec!["https://x.test/".into()]);
        assert_eq!(
            Gate::new(&w, Mode::Replay, None).err(),
            Some(WorldError::BadHost("https://x.test/".into()))
        );
    }

    #[test]
    fn an_open_world_sends_everything_to_the_network() {
        let mut w = world();
        w.network = Some(plumb_protocol::world::NetworkMode::Open);
        let mut gate = Gate::new(&w, Mode::Replay, None).unwrap();
        assert_eq!(
            gate.decide("GET", "https://api.test/runs"),
            Ok(Decision::Open)
        );
        assert_eq!(
            gate.decide("GET", "http://127.0.0.1:1/timelines/index.json"),
            Ok(Decision::Open)
        );
    }

    #[test]
    fn polls_are_recognised() {
        let gate = Gate::new(&world(), Mode::Replay, None).unwrap();
        assert!(gate.is_poll("get", "http://127.0.0.1:9/timelines/r1/events.json?from=3"));
        assert!(!gate.is_poll("POST", "http://127.0.0.1:9/timelines/r1/events.json?from=3"));
        assert!(!gate.is_poll("GET", "http://127.0.0.1:9/timelines/index.json"));
    }

    #[test]
    fn an_added_fixture_answers_and_replaces_one_of_its_name() {
        let mut gate = Gate::new(&world(), Mode::Replay, None).unwrap();
        let url = "http://127.0.0.1:1/__plumb/components/badge";
        assert!(matches!(
            gate.decide("GET", url).unwrap(),
            Decision::Fixture { name, .. } if name == "any-local"
        ));
        gate.add_fixture("badge".into(), fixture(None, "*/__plumb/components/badge"));
        let Decision::Fixture { name, fixture: f } = gate.decide("GET", url).unwrap() else {
            panic!("no fixture answered");
        };
        assert_eq!(name, "badge");
        assert_eq!(f.matches.method, None);
        gate.add_fixture(
            "badge".into(),
            fixture(Some("GET"), "*/__plumb/components/badge"),
        );
        let Decision::Fixture { name, fixture: f } = gate.decide("GET", url).unwrap() else {
            panic!("no fixture answered");
        };
        assert_eq!(name, "badge");
        assert_eq!(f.matches.method.as_deref(), Some("GET"), "replaced");
    }
}
