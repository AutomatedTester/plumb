//! Tape drift: whether the real source still answers a taped request the
//! way the tape says (spec/world.md, "Tapes"). The nightly drift job
//! replays each tape's requests and compares each live response with the
//! taped one by shape, not by value: the status, the content type, and for
//! JSON the keys and the type at each path. Values are expected to change.

use plumb_protocol::world::{BodyEncoding, HeaderValue, Tape, TapeResponse};
use serde_json::Value;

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
        match self {
            Change::Status { taped, live } => write!(f, "status was {taped}, now {live}"),
            Change::ContentType { taped, live } => {
                write!(f, "content type was {taped}, now {live}")
            }
            Change::Type { path, taped, live } => write!(f, "{path} was {taped}, now {live}"),
            Change::Removed { path } => write!(f, "{path} is gone"),
            Change::Added { path } => write!(f, "{path} is new"),
            Change::Unreachable(why) => write!(f, "the request failed: {why}"),
        }
    }
}

/// How `live` drifted from `taped`; empty when the shape still holds.
pub fn compare(taped: &TapeResponse, live: &TapeResponse) -> Vec<Change> {
    let mut changes = Vec::new();
    if taped.status != live.status {
        changes.push(Change::Status {
            taped: taped.status,
            live: live.status,
        });
    }
    let (taped_kind, live_kind) = (content_type(taped), content_type(live));
    if taped_kind != live_kind {
        changes.push(Change::ContentType {
            taped: taped_kind.clone(),
            live: live_kind.clone(),
        });
    }
    // A changed content type says it all; bodies compare only as JSON.
    if is_json(&taped_kind) && taped_kind == live_kind {
        if let Some(taped) = json_body(taped) {
            match json_body(live) {
                Some(live) => diff("$", &taped, &live, &mut changes),
                None if live.body.is_some() => changes.push(Change::Type {
                    path: "$".into(),
                    taped: kind(&taped).into(),
                    live: "not JSON".into(),
                }),
                None => {}
            }
        }
    }
    changes
}

/// The media type, lower case, without parameters; empty when absent.
fn content_type(r: &TapeResponse) -> String {
    let value = match r.headers.as_ref().and_then(|h| h.get("content-type")) {
        Some(HeaderValue::One(v)) => v.as_str(),
        Some(HeaderValue::Many(vs)) => vs.first().map_or("", String::as_str),
        None => "",
    };
    value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

fn is_json(media_type: &str) -> bool {
    media_type == "application/json" || media_type.ends_with("+json")
}

fn json_body(r: &TapeResponse) -> Option<Value> {
    let body = r.body.as_deref()?;
    match r.encoding {
        Some(BodyEncoding::Base64) => None,
        _ => serde_json::from_str(body).ok(),
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// The shape every element of an array shares: objects merge key by key,
/// and the first element of each other kind stands for the rest.
fn element(items: &[Value]) -> Option<Value> {
    let mut merged: Option<Value> = None;
    for item in items {
        merged = Some(match (merged, item) {
            (Some(Value::Object(mut acc)), Value::Object(more)) => {
                for (k, v) in more {
                    match acc.get_mut(k) {
                        Some(Value::Null) | None => {
                            acc.insert(k.clone(), v.clone());
                        }
                        Some(Value::Array(a)) => {
                            if let Value::Array(b) = v {
                                a.extend(b.iter().cloned());
                            }
                        }
                        Some(_) => {}
                    }
                }
                Value::Object(acc)
            }
            (Some(acc), _) => acc,
            (None, item) => item.clone(),
        });
    }
    merged
}

/// Compares two JSON values by shape, writing changes by path in key order.
fn diff(path: &str, taped: &Value, live: &Value, changes: &mut Vec<Change>) {
    match (taped, live) {
        (Value::Object(a), Value::Object(b)) => {
            let keys: std::collections::BTreeSet<&String> = a.keys().chain(b.keys()).collect();
            for key in keys {
                let at = format!("{path}.{key}");
                match (a.get(key), b.get(key)) {
                    (Some(x), Some(y)) => diff(&at, x, y, changes),
                    (Some(_), None) => changes.push(Change::Removed { path: at }),
                    (None, Some(_)) => changes.push(Change::Added { path: at }),
                    (None, None) => {}
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            if let (Some(x), Some(y)) = (element(a), element(b)) {
                diff(&format!("{path}[]"), &x, &y, changes);
            }
        }
        (a, b) if kind(a) != kind(b) => changes.push(Change::Type {
            path: path.to_owned(),
            taped: kind(a).into(),
            live: kind(b).into(),
        }),
        _ => {}
    }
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
    tape.entries
        .iter()
        .enumerate()
        .filter_map(|(i, entry)| {
            let changes = match live(i) {
                Ok(response) => compare(&entry.response, &response),
                Err(why) => vec![Change::Unreachable(why)],
            };
            (!changes.is_empty()).then(|| Drifted {
                entry: i,
                method: entry.request.method.clone(),
                url: entry.request.url.clone(),
                changes,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use plumb_protocol::world::{TapeEntry, TapeRequest};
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
