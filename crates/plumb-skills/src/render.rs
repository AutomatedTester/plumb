//! Writes a source out for a target, and finds what is wrong with it
//! (`spec/skills.md`, "References").

use plumb_protocol::protocol::Method;
use serde_json::{Map, Value};

use crate::protocol::{is_placeholder, option, Protocol};

/// Who a source is written out for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// An agent with a shell and the `plumb` command.
    Cli,
    /// An agent with `plumb mcp`'s tools.
    Mcp,
}

/// What references are checked against.
pub struct Context<'a> {
    pub protocol: &'a Protocol,
    /// The names of all skills.
    pub skills: &'a [&'a str],
}

/// A source written out. Lines count from 0.
#[derive(Debug, Default)]
pub struct Rendered {
    pub text: String,
    pub problems: Vec<(usize, String)>,
    /// Each `{{command}}`: the words after `plumb`.
    pub commands: Vec<(usize, Vec<String>)>,
    /// The methods named with `{{tool}}` or `{{call}}`.
    pub tools: Vec<String>,
}

/// Stands for a reference where names written out are looked for.
const HOLE: char = '\u{fffc}';

/// Languages of the fenced blocks that hold Plumb's own words. A block in
/// any other language is that language's code.
const CHECKED: [&str; 7] = ["", "sh", "bash", "shell", "console", "json", "text"];

pub fn render(context: &Context, source: &str, target: Target) -> Rendered {
    let mut out = Rendered::default();
    let (kept, lines) = only(source, target, &mut out.problems);
    let line_at = |offset: usize| {
        let nth = kept[..offset].matches('\n').count();
        lines.get(nth).copied().unwrap_or(0)
    };
    // The source with each reference as a hole, and the line each of its
    // lines came from: a reference may take up several.
    let mut bare = String::new();
    let mut from = vec![line_at(0)];
    let mut copy = |start: usize, end: usize, text: &mut String, bare: &mut String| {
        text.push_str(&kept[start..end]);
        bare.push_str(&kept[start..end]);
        let breaks = kept[start..end].match_indices('\n');
        from.extend(breaks.map(|(i, _)| line_at(start + i + 1)));
    };
    let mut at = 0;
    while let Some(found) = kept[at..].find("{{") {
        let start = at + found;
        copy(at, start, &mut out.text, &mut bare);
        bare.push(HOLE);
        let line = line_at(start);
        let rest = &kept[start + 2..];
        at = start + 2;
        match reference(context, rest, target, line, &mut out) {
            Ok((text, length)) => {
                out.text.push_str(&text);
                at += length;
            }
            Err(message) => {
                out.problems.push((line, message));
                // Past it, so that what it holds is not reported again.
                if let Some(end) = rest.find("}}") {
                    let more = rest[end + 2..].chars().take_while(|c| *c == '}');
                    at += end + 2 + more.count();
                }
            }
        }
    }
    copy(at, kept.len(), &mut out.text, &mut bare);
    names(context.protocol, &bare, &from, &mut out.problems);
    out
}

/// The lines of `source` that `target` gets, and where each came from.
fn only(source: &str, target: Target, problems: &mut Vec<(usize, String)>) -> (String, Vec<usize>) {
    let mut kept = String::new();
    let mut lines = Vec::new();
    // The part being read: where it opened, and whether it is kept.
    let mut part: Option<(usize, bool)> = None;
    for (i, line) in source.lines().enumerate() {
        let opened = match line.trim() {
            "{{only cli}}" => Some(target == Target::Cli),
            "{{only mcp}}" => Some(target == Target::Mcp),
            _ => None,
        };
        if let Some(keep) = opened {
            if part.is_some() {
                problems.push((i, "{{only}} inside another".into()));
            }
            part = Some((i, keep));
        } else if line.trim() == "{{end}}" {
            if part.take().is_none() {
                problems.push((i, "{{end}} with no {{only}} before it".into()));
            }
        } else if part.map_or(true, |(_, keep)| keep) {
            kept.push_str(line);
            kept.push('\n');
            lines.push(i);
        }
    }
    if let Some((i, _)) = part {
        problems.push((i, "{{only}} with no {{end}} after it".into()));
    }
    (kept, lines)
}

/// Reads the reference that `rest` starts with, after its `{{`: what it is
/// written out as, and its length with the `}}`.
fn reference(
    context: &Context,
    rest: &str,
    target: Target,
    line: usize,
    out: &mut Rendered,
) -> Result<(String, usize), String> {
    let protocol = context.protocol;
    let after = rest.trim_start().strip_prefix("call");
    if let Some(after) = after.filter(|a| a.starts_with(char::is_whitespace)) {
        let (text, length, method) = call(protocol, after, target)?;
        out.tools.push(method.as_str().into());
        return Ok((text, rest.len() - after.len() + length));
    }
    let end = rest.find("}}").ok_or("{{ with no }} after it")?;
    let inside = &rest[..end];
    let words: Vec<&str> = inside.split_whitespace().collect();
    let text = match words[..] {
        ["tool", method] => {
            let method = protocol.method(method)?;
            out.tools.push(method.as_str().into());
            name(method, target)
        }
        ["param", method, path] => {
            protocol.param(protocol.method(method)?, path)?;
            match target {
                Target::Cli if !path.contains('.') => option(path),
                _ => path.into(),
            }
        }
        ["field", of, path] => {
            protocol.field(of, path)?;
            path.into()
        }
        ["value", of, value] => {
            protocol.value(of, None, value)?;
            value.into()
        }
        ["value", of, path, value] => {
            protocol.value(of, Some(path), value)?;
            value.into()
        }
        ["skill", name] => {
            if !context.skills.contains(&name) {
                return Err(format!("no skill named {name}"));
            }
            name.into()
        }
        ["command", ref command @ ..] if !command.is_empty() => {
            if let [noun, verb, ..] = command {
                if let Ok(method) = protocol.method(&format!("{noun}.{verb}")) {
                    return Err(format!(
                        "plumb {noun} {verb} is a method: use {{{{tool {}}}}}",
                        method.as_str()
                    ));
                }
            }
            let words = command.iter().map(|w| w.to_string()).collect();
            out.commands.push((line, words));
            format!("plumb {}", command.join(" "))
        }
        ["literal", ..] if words.len() > 1 => {
            inside.trim_start()["literal".len()..].trim().to_string()
        }
        _ => return Err(format!("{{{{{inside}}}}} is no reference")),
    };
    Ok((text, end + 2))
}

fn name(method: Method, target: Target) -> String {
    match target {
        Target::Cli => {
            let [noun, verb] = method.cli_command();
            format!("plumb {noun} {verb}")
        }
        Target::Mcp => method.mcp_tool(),
    }
}

/// `method`, an optional JSON object, then `}}`.
fn call(
    protocol: &Protocol,
    rest: &str,
    target: Target,
) -> Result<(String, usize, Method), String> {
    let start = rest.len() - rest.trim_start().len();
    let word = rest[start..]
        .split(|c: char| c.is_whitespace() || c == '}')
        .next()
        .unwrap_or_default();
    let method = protocol.method(word)?;
    let mut at = start + word.len();
    at += rest[at..].len() - rest[at..].trim_start().len();
    let mut params = Value::Object(Map::new());
    if rest[at..].starts_with('{') {
        let mut values = serde_json::Deserializer::from_str(&rest[at..]).into_iter::<Value>();
        params = match values.next() {
            Some(Ok(value)) => value,
            Some(Err(e)) => return Err(format!("the call's params are not JSON: {e}")),
            None => return Err("the call's params are not JSON".into()),
        };
        at += values.byte_offset();
    }
    let after = rest[at..].trim_start();
    if !after.starts_with("}}") {
        return Err("a call is a method, one JSON object and }}".into());
    }
    let length = rest.len() - after.len() + 2;
    protocol.call(method, &params)?;
    let text = match target {
        Target::Cli => cli_call(protocol, method, &params),
        Target::Mcp => format!("{} {}", method.mcp_tool(), bare_json(&params)),
    };
    Ok((text, length, method))
}

/// The command that makes a call and prints its reply as JSON.
pub fn cli_call(protocol: &Protocol, method: Method, params: &Value) -> String {
    let mut line = name(method, Target::Cli);
    for (param, value) in params.as_object().into_iter().flatten() {
        let word = match value {
            Value::String(text) if is_placeholder(text) => text.clone(),
            Value::String(text) if protocol.is_text(method, param) => quote(text),
            other => quote(&bare_json(other)),
        };
        line.push_str(&format!(" {} {word}", option(param)));
    }
    line.push_str(" --json");
    line
}

/// `value` as JSON, its placeholders without quotes.
fn bare_json(value: &Value) -> String {
    match value {
        Value::String(text) if is_placeholder(text) => text.clone(),
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(bare_json).collect();
            format!("[{}]", items.join(","))
        }
        Value::Object(map) => {
            let items: Vec<String> = map
                .iter()
                .map(|(name, v)| format!("{}:{}", Value::from(name.as_str()), bare_json(v)))
                .collect();
            format!("{{{}}}", items.join(","))
        }
        other => other.to_string(),
    }
}

/// `text` as one shell word.
fn quote(text: &str) -> String {
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:/@=+,-".contains(c));
    if plain {
        text.into()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// Finds the protocol's names written out where a reference belongs.
fn names(protocol: &Protocol, bare: &str, lines: &[usize], problems: &mut Vec<(usize, String)>) {
    let methods: Vec<(String, String)> = protocol
        .methods()
        .into_iter()
        .flat_map(|m| {
            let reference = format!("{{{{tool {m}}}}}");
            [
                m.to_string(),
                m.replace('.', "_"),
                format!("mcp__plumb__{}", m.replace('.', "_")),
            ]
            .map(|written| (written, reference.clone()))
        })
        .collect();
    let reserved = protocol.reserved();
    // Every checked word and its line, with an empty one where a sentence
    // or a command cannot go on: a command may be written across lines.
    let mut words: Vec<(usize, &str)> = Vec::new();
    // The fence that is open: what closes it, and whether it is checked.
    let mut fence: Option<(String, bool)> = None;
    for (i, line) in bare.lines().enumerate() {
        let at = lines.get(i).copied().unwrap_or(0);
        let mut problem = |message: String| problems.push((at, message));
        let trimmed = line.trim();
        if let Some((closes, _)) = &fence {
            if trimmed.starts_with(closes.as_str()) && trimmed.chars().all(|c| closes.contains(c)) {
                fence = None;
                words.push((at, ""));
                continue;
            }
        } else if let Some((run, info)) = opens(trimmed) {
            let language = info.split_whitespace().next().unwrap_or("");
            fence = Some((run.into(), CHECKED.contains(&language)));
            words.push((at, ""));
            continue;
        }
        if matches!(fence, Some((_, false))) {
            continue;
        }
        if trimmed.is_empty() {
            words.push((at, ""));
        }
        words.extend(shell_words(line).map(|word| (at, word)));
        for (written, reference) in &methods {
            if holds(line, written) {
                problem(format!("{written} is written out: use {reference}"));
            }
        }
        if fence.is_some() {
            if runs_plumb(line, protocol) {
                problem("a plumb command is written out: use {{command ...}}".into());
            }
            continue;
        }
        let Some(spans) = spans(line) else {
            problem("a code span ends on the line it starts on".into());
            continue;
        };
        for span in spans {
            if let Some(reference) = reserved.get(span) {
                problem(format!(
                    "`{span}` is written out: use {reference}, or {{{{literal {span}}}}} if it is \
                     not Plumb's"
                ));
            } else if runs_plumb(span, protocol) {
                problem(format!("`{span}` is written out: use {{{{command ...}}}}"));
            }
        }
    }
    let known = protocol.methods();
    for three in words.windows(3) {
        let [(line, "plumb"), (_, noun), (_, verb)] = *three else {
            continue;
        };
        let method = format!("{noun}.{verb}");
        if known.contains(&method.as_str()) {
            problems.push((
                line,
                format!("plumb {noun} {verb} is written out: use {{{{tool {method}}}}}"),
            ));
        }
    }
}

/// What a fence that opens on this line is made of, and what follows it. An
/// info string of a fence of backticks has none itself, or it is a code span.
fn opens(line: &str) -> Option<(&str, &str)> {
    let mark = line.chars().next().filter(|c| "`~".contains(*c))?;
    let info = line.trim_start_matches(mark);
    let run = &line[..line.len() - info.len()];
    (run.len() >= 3 && !(mark == '`' && info.contains('`'))).then_some((run, info))
}

/// The words of `text`, apart from what quotes them or joins commands in a
/// shell or ends a sentence.
fn shell_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c.is_whitespace() || "`$();&|\"'".contains(c))
        .map(|word| word.trim_end_matches(['.', ',', ':', '!', '?']))
        .filter(|word| !word.is_empty() && *word != "\\")
}

/// Whether `text` has `word` with no more of a name on either side.
fn holds(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || "_.-/".contains(c))
            && !after.is_some_and(|c| c.is_alphanumeric() || "_-".contains(c))
            && !is_dotted(&text[at + word.len()..])
    })
}

/// Whether `text` goes on with a dot and more of a name, as a file's does.
fn is_dotted(text: &str) -> bool {
    text.strip_prefix('.')
        .and_then(|t| t.chars().next())
        .is_some_and(char::is_alphanumeric)
}

/// Whether `text` runs `plumb` with an option, or a command that is no
/// method (those are found across lines).
fn runs_plumb(text: &str, protocol: &Protocol) -> bool {
    let words: Vec<&str> = shell_words(text).collect();
    let methods = protocol.methods();
    (0..words.len()).any(|i| {
        let next = words.get(i + 1).copied().unwrap_or_default();
        let verb = words.get(i + 2).copied().unwrap_or_default();
        words[i] == "plumb"
            && next.starts_with(|c: char| c.is_ascii_lowercase() || c == '-')
            && !methods.contains(&format!("{next}.{verb}").as_str())
    })
}

/// What each code span on the line holds, or `None` if one does not end.
fn spans(line: &str) -> Option<Vec<&str>> {
    let mut found = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find('`') {
        let run = rest[start..].chars().take_while(|c| *c == '`').count();
        let inside = &rest[start + run..];
        let end = inside.find(&"`".repeat(run))?;
        found.push(inside[..end].trim());
        rest = &inside[end + run..];
    }
    Some(found)
}
