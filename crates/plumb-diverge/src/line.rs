//! The one-line report CI prints for a failing test.

use std::collections::HashSet;

use plumb_protocol::{
    protocol::{Cause, DivergenceKind},
    timeline::{Event, Stream},
};
use serde_json::Value;

/// The longest a value runs in the line before it is cut.
const MAX_VALUE: usize = 80;
/// The longest a path, URL or name runs before it is cut.
const MAX_PART: usize = 100;
/// The longest the whole line runs.
const MAX_LINE: usize = 300;
/// The longest a cause runs.
const MAX_CAUSE: usize = 200;
/// The longest the whole line runs with its causes.
const MAX_WITH_CAUSES: usize = 700;

/// `s` cut to `max` characters, ending in `…` when cut.
fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let kept: String = s.chars().take(max.saturating_sub(1)).collect();
    format!("{kept}…")
}

fn stream(s: Stream) -> &'static str {
    match s {
        Stream::Action => "action",
        Stream::Tree => "tree",
        Stream::Network => "network",
        Stream::Log => "log",
        Stream::Clock => "clock",
        Stream::Frame => "frame",
        Stream::Service => "service",
        Stream::Span => "span",
    }
}

/// A value as compact JSON on one line, cut to [`MAX_VALUE`] characters.
fn value(v: Option<&Value>) -> String {
    let Some(v) = v else {
        return "absent".into();
    };
    cut(&v.to_string(), MAX_VALUE)
}

/// A string field, cut to [`MAX_PART`].
fn text(body: &Value, field: &str) -> Option<String> {
    Some(cut(body.get(field)?.as_str()?, MAX_PART))
}

/// What the event is about, when its stream says: `GET <url>` for a
/// request, `tap button "Save"` for an action.
fn subject(e: &Event) -> Option<String> {
    let b = &e.body;
    match e.stream {
        Stream::Network => Some(format!("{} {}", text(b, "method")?, text(b, "url")?)),
        Stream::Action => {
            let mut s = text(b, "intent")?;
            if let Some(role) = text(b, "role") {
                s = format!("{s} {role}");
            }
            if b.get("name").is_some() {
                s = format!("{s} {}", value(b.get("name")));
            }
            Some(s)
        }
        Stream::Service => {
            let process = &e.origin.as_ref()?.process;
            Some(match text(b, "kind")?.as_str() {
                "query" => format!("{process}'s query {}", text(b, "statement")?),
                "job" => format!("{process}'s job {}", text(b, "job")?),
                _ => format!("{process}'s {} {}", text(b, "method")?, text(b, "path")?),
            })
        }
        _ => None,
    }
}

/// The whole event in a few words.
fn describe(e: &Event) -> String {
    let b = &e.body;
    let what = match e.stream {
        Stream::Network => subject(e).map(|s| match text(b, "phase").as_deref() {
            Some("request") => format!("{s} was sent"),
            Some("response") => format!("{s} was answered {}", value(b.get("status"))),
            Some("error") => format!("{s} failed: {}", value(b.get("error"))),
            Some("refused") => format!("{s} was refused"),
            _ => s,
        }),
        Stream::Action => subject(e),
        Stream::Service => subject(e).map(|s| {
            if let Some(rows) = b.get("rows") {
                let plural = if rows == 1 { "" } else { "s" };
                return format!("{s} returning {rows} row{plural}");
            }
            let status = b.get("status").map(|s| format!(" {s}"));
            let phase = text(b, "phase").unwrap_or_default();
            format!("{s} {phase}{}", status.unwrap_or_default())
        }),
        Stream::Clock => match text(b, "kind").as_deref() {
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

/// A path and the value on each side there.
type Difference<'a> = (String, Option<&'a Value>, Option<&'a Value>);

/// The first place where two compared bodies differ. In a tree, what a
/// node is comes before where it is: a changed name usually moves its
/// bounds too, and the name says more.
fn first_difference<'a>(a: &'a Value, b: &'a Value) -> Option<Difference<'a>> {
    let whole = |skip| differs(String::new(), Some(a), Some(b), skip);
    if a.get("tree").is_some() {
        return whole(Some("bounds")).or_else(|| whole(None));
    }
    whole(None)
}

/// The first place, in document order, where two values differ, leaving
/// out fields named `skip`. A node's children come after its own fields.
fn differs<'a>(
    path: String,
    a: Option<&'a Value>,
    b: Option<&'a Value>,
    skip: Option<&str>,
) -> Option<Difference<'a>> {
    match (a, b) {
        (Some(Value::Object(x)), Some(Value::Object(y))) => {
            let mut keys: Vec<&String> = x.keys().collect();
            keys.extend(y.keys().filter(|k| !x.contains_key(*k)));
            if skip.is_some() {
                keys.retain(|k| skip != Some(k.as_str()));
                keys.sort_by_key(|k| *k == "children");
            }
            keys.into_iter().find_map(|k| {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                differs(p, x.get(k), y.get(k), skip)
            })
        }
        (Some(Value::Array(x)), Some(Value::Array(y))) => (0..x.len().max(y.len()))
            .find_map(|i| differs(format!("{path}[{i}]"), x.get(i), y.get(i), skip)),
        _ if a == b => None,
        _ => Some((path, a, b)),
    }
}

fn one_line(s: String) -> String {
    cut(&s.replace(['\n', '\r'], " "), MAX_LINE)
}

/// A cause in one line: `service:pricing's query SELECT ...: rows is 2, was
/// 1`. Each side is an event with what the comparison compared of it.
pub(crate) fn cause(
    event: Option<(&Event, &Value)>,
    counterpart: Option<(&Event, &Value)>,
) -> String {
    let named = |e: &Event, words: String| match (e.stream, &e.origin) {
        // A service event's words name its process already.
        (Stream::Service, _) | (_, None) => words,
        (_, Some(o)) => format!("{}'s {words}", o.process),
    };
    let line = match (event, counterpart) {
        (Some((e, x)), Some((_, y))) => {
            let lead = named(e, subject(e).unwrap_or_else(|| stream(e.stream).into()));
            match first_difference(x, y) {
                Some((path, x, y)) => {
                    let path = cut(&path, MAX_PART);
                    format!("{lead}: {path} is {}, was {}", value(x), value(y))
                }
                None => format!("{lead} differs"),
            }
        }
        (Some((e, _)), None) => format!("{} is new", named(e, describe(e))),
        (None, Some((c, _))) => format!("{} never happened", named(c, describe(c))),
        (None, None) => String::new(),
    };
    cut(&line.replace(['\n', '\r'], " "), MAX_CAUSE)
}

/// The report followed by its causes, each after `because`: the deepest
/// always, then as many of the nearest as fit. One in the same words as
/// another, such as a call a service repeats, is said once.
/// `left_out` more were not listed at all.
pub(crate) fn with_causes(line: String, causes: &[Cause], left_out: usize) -> String {
    let Some((deepest, nearer)) = causes.split_last() else {
        return line;
    };
    let words = |c: &Cause| format!(", because {}", c.line);
    let mut out = line;
    let last = words(deepest);
    // Room for the deepest and for saying how many were left out.
    let room = MAX_WITH_CAUSES - last.chars().count() - 24;
    let mut said = HashSet::from([deepest.line.as_str()]);
    let nearer: Vec<&Cause> = nearer.iter().filter(|c| said.insert(&c.line)).collect();
    let mut left = nearer.len() + left_out;
    for c in nearer {
        let next = words(c);
        if out.chars().count() + next.chars().count() > room {
            break;
        }
        out.push_str(&next);
        left -= 1;
    }
    if left > 0 {
        out.push_str(&format!(", and {left} more"));
    }
    out + &last
}

pub(crate) fn report(
    kind: DivergenceKind,
    run: &str,
    baseline: &str,
    event: Option<(&Event, &Value)>,
    counterpart: Option<(&Event, &Value)>,
) -> String {
    // Each event with what the comparison compared of it, so the line names
    // the field that broke the match.
    let (event, compared_e) = (event.map(|(e, _)| e), event.map(|(_, v)| v));
    let (counterpart, compared_c) = (counterpart.map(|(c, _)| c), counterpart.map(|(_, v)| v));
    let line = match (kind, event, counterpart) {
        (DivergenceKind::Changed, Some(e), Some(c)) => {
            let at = format!("event {} ({})", e.seq, stream(e.stream));
            let (ea, ca) = (
                compared_e.cloned().unwrap_or_default(),
                compared_c.cloned().unwrap_or_default(),
            );
            let diff = (e.stream == c.stream)
                .then(|| first_difference(&ea, &ca))
                .flatten()
                .filter(|(path, _, _)| !path.is_empty());
            match diff {
                Some((path, x, y)) => {
                    let path = cut(&path, MAX_PART);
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
