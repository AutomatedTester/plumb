//! The one-line report CI prints for a failing test.

use plumb_protocol::{
    protocol::DivergenceKind,
    timeline::{Event, Stream},
};
use serde_json::Value;

/// The longest a value runs in the line before it is cut.
const MAX_VALUE: usize = 80;

fn stream(s: Stream) -> &'static str {
    match s {
        Stream::Action => "action",
        Stream::Tree => "tree",
        Stream::Network => "network",
        Stream::Log => "log",
        Stream::Clock => "clock",
        Stream::Frame => "frame",
    }
}

/// A value as compact JSON on one line, cut to [`MAX_VALUE`] characters.
fn value(v: Option<&Value>) -> String {
    let Some(v) = v else {
        return "absent".into();
    };
    let s = v.to_string();
    if s.chars().count() <= MAX_VALUE {
        return s;
    }
    let cut: String = s.chars().take(MAX_VALUE).collect();
    format!("{cut}…")
}

fn text<'a>(body: &'a Value, field: &str) -> Option<&'a str> {
    body.get(field)?.as_str()
}

/// What the event is about, when its stream says: `GET <url>` for a
/// request, `tap button "Save"` for an action.
fn subject(e: &Event) -> Option<String> {
    let b = &e.body;
    match e.stream {
        Stream::Network => Some(format!("{} {}", text(b, "method")?, text(b, "url")?)),
        Stream::Action => {
            let mut s = text(b, "intent")?.to_string();
            if let Some(role) = text(b, "role") {
                s = format!("{s} {role}");
            }
            if b.get("name").is_some() {
                s = format!("{s} {}", value(b.get("name")));
            }
            Some(s)
        }
        _ => None,
    }
}

/// The whole event in a few words.
fn describe(e: &Event) -> String {
    let b = &e.body;
    let what = match e.stream {
        Stream::Network => subject(e).map(|s| match text(b, "phase") {
            Some("request") => format!("{s} was sent"),
            Some("response") => format!("{s} was answered {}", value(b.get("status"))),
            Some("error") => format!("{s} failed: {}", value(b.get("error"))),
            Some("refused") => format!("{s} was refused"),
            _ => s,
        }),
        Stream::Action => subject(e),
        Stream::Clock => match text(b, "kind") {
            Some("start") => Some(format!("the clock started, {}", value(b.get("mode")))),
            Some("advance") => Some(format!(
                "the clock advanced from {} to {}",
                value(b.get("from")),
                value(b.get("to"))
            )),
            _ => None,
        },
        _ => None,
    };
    what.unwrap_or_else(|| value(Some(b)))
}

/// The first place, in document order, where two values differ, as a path
/// and the value on each side.
fn first_difference<'a>(
    path: String,
    a: Option<&'a Value>,
    b: Option<&'a Value>,
) -> Option<(String, Option<&'a Value>, Option<&'a Value>)> {
    match (a, b) {
        (Some(Value::Object(x)), Some(Value::Object(y))) => {
            let mut keys: Vec<&String> = x.keys().collect();
            keys.extend(y.keys().filter(|k| !x.contains_key(*k)));
            keys.into_iter().find_map(|k| {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                first_difference(p, x.get(k), y.get(k))
            })
        }
        (Some(Value::Array(x)), Some(Value::Array(y))) => (0..x.len().max(y.len()))
            .find_map(|i| first_difference(format!("{path}[{i}]"), x.get(i), y.get(i))),
        _ if a == b => None,
        _ => Some((path, a, b)),
    }
}

/// Strips what differs between any two runs, as the comparison does.
fn comparable(e: &Event) -> Value {
    let mut body = e.body.clone();
    if e.stream == Stream::Network {
        if let Some(obj) = body.as_object_mut() {
            for field in super::NETWORK_NOISE {
                obj.remove(field);
            }
        }
    }
    body
}

fn one_line(s: String) -> String {
    s.replace(['\n', '\r'], " ")
}

pub(crate) fn report(
    kind: DivergenceKind,
    run: &str,
    baseline: &str,
    event: Option<&Event>,
    counterpart: Option<&Event>,
) -> String {
    let line = match (kind, event, counterpart) {
        (DivergenceKind::Changed, Some(e), Some(c)) => {
            let at = format!("event {} ({})", e.seq, stream(e.stream));
            let (ea, ca) = (comparable(e), comparable(c));
            let diff = (e.stream == c.stream)
                .then(|| first_difference(String::new(), Some(&ea), Some(&ca)))
                .flatten()
                .filter(|(path, _, _)| !path.is_empty());
            match diff {
                Some((path, x, y)) => {
                    let lead = subject(e).map_or(String::new(), |s| format!("{s}: "));
                    format!(
                        "{at}: {lead}{path} is {}; the baseline {baseline} had {} at event {}",
                        value(x),
                        value(y),
                        c.seq
                    )
                }
                None => format!(
                    "{at}: {}; the baseline {baseline} had event {} ({}): {}",
                    describe(e),
                    c.seq,
                    stream(c.stream),
                    describe(c)
                ),
            }
        }
        (DivergenceKind::Extra, Some(e), _) => {
            let never = if e.stream == Stream::Network {
                "never made it"
            } else {
                "had no such event"
            };
            format!(
                "event {} ({}): {}; the baseline {baseline} {never}",
                e.seq,
                stream(e.stream),
                describe(e)
            )
        }
        (DivergenceKind::Missing, _, Some(c)) => format!(
            "{run} never had the baseline {baseline}'s event {} ({}): {}",
            c.seq,
            stream(c.stream),
            describe(c)
        ),
        _ => format!("{run} differs from the baseline {baseline}"),
    };
    one_line(line)
}
