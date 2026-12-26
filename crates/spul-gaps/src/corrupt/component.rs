//! Vue and Svelte components: a file that holds a script and what the
//! component shows. The script's functions are corrupted as any others. What
//! it shows, and what its script does each time one is made, is the
//! component's own, which then shows nothing.

use std::ops::Range;

use super::{functions_in, Found, Function, Language};

/// Whose file it is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Framework {
    Vue,
    Svelte,
}

impl Framework {
    pub(super) fn of(path: &str) -> Option<Framework> {
        Some(match path.rsplit_once('.')?.1 {
            "vue" => Framework::Vue,
            "svelte" => Framework::Svelte,
            _ => return None,
        })
    }
}

/// A block of the file: `<script setup lang="ts">...</script>`.
struct Block<'a> {
    tag: &'a str,
    /// What stands in its first tag after its name.
    attributes: &'a str,
    whole: Range<usize>,
    inner: Range<usize>,
}

impl Block<'_> {
    /// The value of an attribute, empty when it has none. `None` without it.
    fn attribute(&self, name: &str) -> Option<&str> {
        let mut rest = self.attributes;
        loop {
            rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
            if rest.is_empty() {
                return None;
            }
            let end = rest.find(|c: char| c.is_whitespace() || c == '=');
            let (own, after) = rest.split_at(end.unwrap_or(rest.len()));
            let after = after.trim_start();
            let value = match after.strip_prefix('=').map(str::trim_start) {
                None => {
                    rest = after;
                    ""
                }
                Some(v) => {
                    let quote = v.chars().next().filter(|c| matches!(c, '"' | '\''));
                    let (value, after) = match quote {
                        Some(q) => v[1..].split_once(q)?,
                        None => v.split_at(v.find(char::is_whitespace).unwrap_or(v.len())),
                    };
                    rest = after;
                    value
                }
            };
            if own == name {
                return Some(value);
            }
            if own.is_empty() && value.is_empty() {
                return None;
            }
        }
    }
}

/// Where the tag that starts at `from` ends, past its `>`. One in quotes or
/// in braces is not its end.
fn tag_end(source: &str, from: usize) -> Option<usize> {
    let mut quote = None;
    let mut braces = 0usize;
    for (i, b) in source.bytes().enumerate().skip(from) {
        match (quote, b) {
            (Some(q), _) if b == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'{') => braces += 1,
            (None, b'}') => braces = braces.saturating_sub(1),
            (None, b'>') if braces == 0 => return Some(i + 1),
            _ => {}
        }
    }
    None
}

/// The name of the tag that `source` starts with, after its `<`.
fn tag_name(source: &str) -> &str {
    let part = |c: char| c.is_alphanumeric() || matches!(c, '-' | ':' | '.' | '_');
    &source[..source.find(|c| !part(c)).unwrap_or(source.len())]
}

/// Where the block `tag` that was opened before `from` is closed: the place
/// of its last tag, and past it. A template holds templates; what is in a
/// script or a style is only text.
fn closed(source: &str, tag: &str, from: usize) -> Option<(usize, usize)> {
    let mut depth = 1;
    let mut at = from;
    loop {
        at += source[at..].find('<')?;
        let rest = &source[at..];
        if rest.strip_prefix("</").is_some_and(|r| tag_name(r) == tag) {
            let end = tag_end(source, at)?;
            depth -= 1;
            if depth == 0 {
                return Some((at, end));
            }
            at = end;
        } else if tag == "template" && rest.starts_with("<!--") {
            at += rest.find("-->")? + 3;
        } else if tag == "template" && tag_name(&rest[1..]) == tag {
            let end = tag_end(source, at)?;
            if !source[..end].ends_with("/>") {
                depth += 1;
            }
            at = end;
        } else {
            at += 1;
        }
    }
}

/// The blocks of a file, in order. In Svelte what is in none of them is what
/// the component shows, so only those that show nothing are blocks there.
/// `None` when one is not closed.
fn blocks(framework: Framework, source: &str) -> Option<Vec<Block<'_>>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(next) = source[at..].find('<') {
        at += next;
        let rest = &source[at..];
        if rest.starts_with("<!--") {
            at += rest.find("-->")? + 3;
            continue;
        }
        let tag = tag_name(&rest[1..]);
        let is_block = match framework {
            Framework::Vue => !tag.is_empty(),
            Framework::Svelte => matches!(tag, "script" | "style" | "svelte:options"),
        };
        if !is_block {
            at += 1;
            continue;
        }
        let start = tag_end(source, at)?;
        let (end, past) = match source[..start].ends_with("/>") {
            true => (start, start),
            false => closed(source, tag, start)?,
        };
        out.push(Block {
            tag,
            attributes: &source[at + 1 + tag.len()..start - 1],
            whole: at..past,
            inner: start..end,
        });
        at = past;
    }
    Some(out)
}

/// `source` with only what is in `kept` left: the rest is spaces, so that
/// all that stays is where it was.
fn only(source: &str, kept: &[Range<usize>]) -> String {
    let mut out: Vec<u8> = source
        .bytes()
        .map(|b| if b == b'\n' { b } else { b' ' })
        .collect();
    for range in kept {
        out[range.clone()].copy_from_slice(&source.as_bytes()[range.clone()]);
    }
    String::from_utf8(out).expect("whole characters")
}

/// `source` without its comments, which are spaces.
fn without_comments(source: &str) -> String {
    let mut kept = Vec::new();
    let mut at = 0;
    while let Some(from) = source[at..].find("<!--") {
        kept.push(at..at + from);
        let end = source[at + from..].find("-->");
        at = end.map_or(source.len(), |end| at + from + end + 3);
    }
    kept.push(at..source.len());
    only(source, &kept)
}

/// The first line that changed and has something of `text` on it. Where
/// lines went, one of the two around them.
fn first_changed(text: &str, changed: &[(usize, usize)]) -> Option<usize> {
    let lines: Vec<&str> = text.lines().collect();
    let has = |n: usize| n > 0 && lines.get(n - 1).is_some_and(|l| !l.trim().is_empty());
    let within = |&(from, to): &(usize, usize)| match from <= to {
        true => (from..=to.min(lines.len())).find(|&n| has(n)),
        false => Some(to)
            .filter(|&n| has(n))
            .or(Some(from))
            .filter(|&n| has(n)),
    };
    changed.iter().filter_map(within).min()
}

/// As [`super::functions`], of a component. `name` is its own.
pub(super) fn functions(
    framework: Framework,
    name: &str,
    source: &str,
    changed: &[(usize, usize)],
) -> Option<Found> {
    let blocks = blocks(framework, source)?;
    let mut functions = Vec::new();
    // The first line that changed of the component's own code, and of what
    // runs once for all of them.
    let (mut own, mut outside) = (None::<usize>, None::<usize>);
    let first = |line: Option<usize>, other: Option<usize>| line.into_iter().chain(other).min();
    for script in blocks.iter().filter(|b| b.tag == "script") {
        let language = match script.attribute("lang") {
            Some("ts") => Language::TypeScript,
            Some("tsx") => Language::Tsx,
            _ => Language::JavaScript,
        };
        let code = only(source, std::slice::from_ref(&script.inner));
        let found = functions_in(language, &code, source, changed)?;
        functions.extend(found.functions);
        let once = match framework {
            Framework::Vue => script.attribute("setup").is_none(),
            Framework::Svelte => {
                script.attribute("module").is_some()
                    || script.attribute("context") == Some("module")
            }
        };
        match once {
            true => outside = first(outside, found.outside),
            false => own = first(own, found.outside),
        }
    }
    let shown: Vec<Range<usize>> = match framework {
        Framework::Vue => {
            let template = blocks.iter().filter(|b| b.tag == "template");
            template.map(|b| b.inner.clone()).collect()
        }
        Framework::Svelte => {
            let ends = blocks.iter().map(|b| b.whole.end);
            let starts = blocks.iter().map(|b| b.whole.start);
            std::iter::once(0)
                .chain(ends)
                .zip(starts.chain([source.len()]))
                .map(|(from, to)| from..to)
                .collect()
        }
    };
    let text = without_comments(&only(source, &shown));
    own = first(own, first_changed(&text, changed));
    // Only HTML can be emptied with a comment.
    let is_html =
        |b: &Block| b.tag != "template" || matches!(b.attribute("lang"), None | Some("html"));
    let can_empty = !text.trim().is_empty() && blocks.iter().all(is_html);
    match own {
        Some(line) if can_empty => functions.push(emptied(name, line, source, &shown)),
        _ => outside = first(outside, own),
    }
    functions.sort_by_key(|f| f.line);
    Some(Found { functions, outside })
}

/// The component, showing nothing. What it is changed to that does the same
/// differs in space alone.
fn emptied(name: &str, line: usize, source: &str, shown: &[Range<usize>]) -> Function {
    let with = |made: &dyn Fn(&str) -> String| {
        let mut out = source.to_owned();
        let some = |r: &&Range<usize>| !source[(*r).clone()].trim().is_empty();
        for range in shown.iter().rev().filter(some) {
            out.replace_range(range.clone(), &made(&source[range.clone()]));
        }
        out
    };
    Function {
        name: name.to_owned(),
        line,
        returns: false,
        corrupted: with(&|_| "<!-- -->".into()),
        same: with(&|text| format!("\n\n{text}\n")),
        silent: None,
    }
}
