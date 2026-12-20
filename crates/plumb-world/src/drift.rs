//! Tape drift: whether the real source still answers a taped request the
//! way the tape says (spec/world.md, "Tapes"). The nightly drift job
//! replays each tape's requests and compares each live response with the
//! taped one by shape, not by value: the status, the content type, and for
//! JSON the keys and the type at each path. Values are expected to change.

use plumb_protocol::world::{Tape, TapeResponse};

/// One way a live response's shape differs from its tape's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Status {
        taped: u16,
        live: u16,
    },
    ContentType {
        taped: String,
        live: String,
    },
    /// A JSON value at `path` (such as `$.runs[].id`) changed type.
    Type {
        path: String,
        taped: String,
        live: String,
    },
    /// A key the tape has is gone.
    Removed {
        path: String,
    },
    /// A key the tape lacks is new.
    Added {
        path: String,
    },
    /// The request failed: the source is gone or refused it.
    Unreachable(String),
}

impl std::fmt::Display for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let _ = f;
        Ok(())
    }
}

/// How `live` drifted from `taped`; empty when the shape still holds.
pub fn compare(taped: &TapeResponse, live: &TapeResponse) -> Vec<Change> {
    let _ = (taped, live);
    Vec::new()
}

/// One entry of a tape whose response drifted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drifted {
    pub entry: usize,
    pub method: String,
    pub url: String,
    pub changes: Vec<Change>,
}

/// Compares each live response with its tape entry, in order. `live` gives
/// the response for entry `i`, or an error saying why the request failed,
/// which counts as drift.
pub fn check(
    tape: &Tape,
    mut live: impl FnMut(usize) -> Result<TapeResponse, String>,
) -> Vec<Drifted> {
    let _ = (tape, &mut live);
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use plumb_protocol::world::{HeaderValue, TapeEntry, TapeRequest};
    use std::collections::BTreeMap;

    fn response(status: u16, kind: Option<&str>, body: &str) -> TapeResponse {
        TapeResponse {
            status,
            headers: kind
                .map(|k| BTreeMap::from([("content-type".to_owned(), HeaderValue::One(k.into()))])),
            body: (!body.is_empty()).then(|| body.to_owned()),
            encoding: None,
        }
    }

    fn json(body: &str) -> TapeResponse {
        response(200, Some("application/json; charset=utf-8"), body)
    }

    #[test]
    fn new_values_of_the_same_shape_are_not_drift() {
        assert_eq!(
            compare(
                &json(r#"{"runs":[{"id":"r1","n":1,"ok":true,"tag":null}]}"#),
                &json(
                    r#"{"runs":[{"id":"r9","n":7,"ok":false,"tag":null},{"id":"r2","n":2,"ok":true,"tag":null}]}"#
                ),
            ),
            vec![]
        );
        assert_eq!(
            compare(
                &response(200, Some("text/html"), "<p>a</p>"),
                &response(200, Some("text/html"), "<p>b</p>")
            ),
            vec![]
        );
    }

    #[test]
    fn a_changed_status_or_content_type_is_drift() {
        assert_eq!(
            compare(
                &json("{}"),
                &response(404, Some("text/html"), "<p>gone</p>")
            ),
            vec![
                Change::Status {
                    taped: 200,
                    live: 404
                },
                Change::ContentType {
                    taped: "application/json".into(),
                    live: "text/html".into()
                },
            ]
        );
    }

    #[test]
    fn json_keys_and_types_are_compared_by_path() {
        let changes = compare(
            &json(r#"{"runs":[{"id":"r1","n":1}],"total":1,"next":null}"#),
            &json(r#"{"runs":[{"id":2,"name":"x"}],"next":"abc"}"#),
        );
        assert_eq!(
            changes,
            vec![
                Change::Type {
                    path: "$.next".into(),
                    taped: "null".into(),
                    live: "string".into()
                },
                Change::Type {
                    path: "$.runs[].id".into(),
                    taped: "string".into(),
                    live: "number".into()
                },
                Change::Removed {
                    path: "$.runs[].n".into()
                },
                Change::Added {
                    path: "$.runs[].name".into()
                },
                Change::Removed {
                    path: "$.total".into()
                },
            ]
        );
        assert_eq!(changes[1].to_string(), "$.runs[].id was string, now number");
        assert_eq!(changes[2].to_string(), "$.runs[].n is gone");
        assert_eq!(changes[3].to_string(), "$.runs[].name is new");
    }

    #[test]
    fn an_empty_array_says_nothing_about_its_elements() {
        assert_eq!(
            compare(&json(r#"{"a":[]}"#), &json(r#"{"a":[{"x":1}]}"#)),
            vec![]
        );
        assert_eq!(compare(&json(r#"{"a":[1]}"#), &json(r#"{"a":[]}"#)), vec![]);
    }

    #[test]
    fn json_that_no_longer_parses_is_drift() {
        assert_eq!(
            compare(&json(r#"{"a":1}"#), &json("not json")),
            vec![Change::Type {
                path: "$".into(),
                taped: "object".into(),
                live: "not JSON".into()
            }]
        );
    }

    #[test]
    fn check_reports_each_drifted_entry_and_failed_requests() {
        let entry = |url: &str, r: TapeResponse| TapeEntry {
            request: TapeRequest {
                method: "GET".into(),
                url: url.into(),
                headers: None,
                body: None,
                encoding: None,
            },
            response: r,
        };
        let tape = Tape {
            version: 1,
            test: "t".into(),
            recorded_at: "2026-12-20T15:00:00Z".into(),
            entries: vec![
                entry("https://a.test/same", json(r#"{"a":1}"#)),
                entry("https://a.test/status", json(r#"{"a":1}"#)),
                entry("https://a.test/down", json(r#"{"a":1}"#)),
            ],
        };
        let drifted = check(&tape, |i| match i {
            0 => Ok(json(r#"{"a":2}"#)),
            1 => Ok(response(500, Some("application/json"), r#"{"a":1}"#)),
            _ => Err("connection refused".into()),
        });
        assert_eq!(
            drifted,
            vec![
                Drifted {
                    entry: 1,
                    method: "GET".into(),
                    url: "https://a.test/status".into(),
                    changes: vec![Change::Status {
                        taped: 200,
                        live: 500
                    }],
                },
                Drifted {
                    entry: 2,
                    method: "GET".into(),
                    url: "https://a.test/down".into(),
                    changes: vec![Change::Unreachable("connection refused".into())],
                },
            ]
        );
    }
}
