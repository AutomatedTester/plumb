//! MCP tool definitions generated from the protocol schema.
//!
//! A tool's input schema is its method's params definition and its output
//! schema the result definition, each bundled with every definition it
//! refers to (in any of the spec's schema files) under its own `$defs`, so
//! a host needs nothing else to read it. Definitions from
//! `protocol.schema.json` keep their names; others are named
//! `<file>.<name>`, such as `timeline.Event`.
//!
//! Some MCP hosts take no combinator at the top of an input schema, so in
//! an input schema a top-level `oneOf`, `anyOf`, `allOf` or
//! `if`/`then`/`else` is dropped: what it would have required becomes
//! optional, and the daemon still checks the original. Output schemas keep
//! theirs: they say exactly what the daemon returns.

use std::collections::{BTreeMap, VecDeque};

use plumb_protocol::{
    protocol::Method,
    validate::{PROTOCOL_SCHEMA, SERVICES_SCHEMA, TIMELINE_SCHEMA, WORLD_SCHEMA},
};
use serde_json::{json, Map, Value};

/// The schema files a `$ref` can name, by file name, with the prefix their
/// definitions get once bundled.
const FILES: [(&str, &str, &str); 4] = [
    ("protocol.schema.json", "", PROTOCOL_SCHEMA),
    ("timeline.schema.json", "timeline.", TIMELINE_SCHEMA),
    ("world.schema.json", "world.", WORLD_SCHEMA),
    ("services.schema.json", "services.", SERVICES_SCHEMA),
];

const PROTOCOL: &str = "protocol.schema.json";

/// Keywords dropped from the top of a tool's schema.
const COMBINATORS: [&str; 7] = ["oneOf", "anyOf", "allOf", "if", "then", "else", "not"];

/// The input schema of the tool for `method`.
pub fn input_schema(method: Method) -> Value {
    match method.params_def() {
        Some(def) => bundle(def, true),
        None => empty_object(),
    }
}

/// The output schema of the tool for `method`.
pub fn output_schema(method: Method) -> Value {
    match method.result_def() {
        Some(def) => bundle(def, false),
        None => empty_object(),
    }
}

/// Every tool, as `tools/list` lists it, in the order of [`Method::ALL`].
pub fn tools() -> Vec<Value> {
    Method::ALL
        .into_iter()
        .map(|method| {
            json!({
                "name": method.mcp_tool(),
                "title": method.as_str(),
                "description": description(method),
                "inputSchema": input_schema(method),
                "outputSchema": output_schema(method),
            })
        })
        .collect()
}

/// The params definition's description, else the result's, after the
/// method's name.
fn description(method: Method) -> String {
    let defs = &files()[PROTOCOL]["$defs"];
    let said = [method.params_def(), method.result_def()]
        .into_iter()
        .flatten()
        .find_map(|def| defs[def]["description"].as_str());
    let name = method.as_str();
    match said {
        Some(text) => format!("Plumb's {name} method. {text}"),
        None => format!("Plumb's {name} method. See spec/protocol.schema.json."),
    }
}

fn empty_object() -> Value {
    json!({"type": "object", "additionalProperties": false})
}

fn files() -> &'static BTreeMap<&'static str, Value> {
    static FILES_PARSED: std::sync::OnceLock<BTreeMap<&'static str, Value>> =
        std::sync::OnceLock::new();
    FILES_PARSED.get_or_init(|| {
        FILES
            .iter()
            .map(|(file, _, text)| {
                let value = serde_json::from_str(text)
                    .unwrap_or_else(|e| panic!("{file} is compiled in and is JSON: {e}"));
                (*file, value)
            })
            .collect()
    })
}

fn prefix(file: &str) -> &'static str {
    FILES
        .iter()
        .find(|(name, _, _)| *name == file)
        .map(|(_, prefix, _)| *prefix)
        .unwrap_or_else(|| panic!("no schema file {file}"))
}

/// Where a `$ref` in `file` points: its file and definition name.
fn target<'a>(file: &'a str, reference: &'a str) -> (&'a str, &'a str) {
    let (target_file, pointer) = reference.split_once('#').unwrap_or((reference, ""));
    let target_file = if target_file.is_empty() {
        file
    } else {
        target_file
    };
    let name = pointer
        .strip_prefix("/$defs/")
        .filter(|name| !name.contains('/'))
        .unwrap_or_else(|| panic!("{file}: $ref {reference} does not name a definition"));
    (target_file, name)
}

/// A protocol definition with everything it refers to under `$defs`, its
/// top-level combinators dropped if `flat`.
fn bundle(def: &str, flat: bool) -> Value {
    let mut queue = VecDeque::new();
    let mut bundled = BTreeMap::new();
    let mut root = definition(PROTOCOL, def);
    rewrite(PROTOCOL, &mut root, &mut queue);
    while let Some((file, name)) = queue.pop_front() {
        let key = format!("{}{name}", prefix(file));
        if bundled.contains_key(&key) {
            continue;
        }
        let mut value = definition(file, &name);
        bundled.insert(key, Value::Null);
        rewrite(file, &mut value, &mut queue);
        bundled.insert(format!("{}{name}", prefix(file)), value);
    }
    let Value::Object(mut top) = root else {
        panic!("{def} is not an object schema");
    };
    if flat {
        flatten(&mut top);
    }
    if !bundled.is_empty() {
        top.insert("$defs".into(), Value::Object(bundled.into_iter().collect()));
    }
    Value::Object(top)
}

fn definition(file: &str, name: &str) -> Value {
    files()[file]["$defs"]
        .get(name)
        .cloned()
        .unwrap_or_else(|| panic!("{file} has no definition {name}"))
}

/// Points every `$ref` in `value` (from `file`) at its bundled name, and
/// queues the definitions it names.
fn rewrite(file: &'static str, value: &mut Value, queue: &mut VecDeque<(&'static str, String)>) {
    match value {
        Value::Object(map) => {
            for (key, v) in map.iter_mut() {
                match (key.as_str(), v) {
                    ("$ref", Value::String(reference)) => {
                        let (target_file, name) = target(file, reference);
                        let target_file = FILES
                            .iter()
                            .map(|(f, _, _)| *f)
                            .find(|f| *f == target_file)
                            .unwrap_or_else(|| panic!("{file}: no schema file {target_file}"));
                        let name = name.to_string();
                        *reference = format!("#/$defs/{}{name}", prefix(target_file));
                        queue.push_back((target_file, name));
                    }
                    (_, v) => rewrite(file, v, queue),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| rewrite(file, v, queue)),
        _ => {}
    }
}

/// Drops the top-level combinators, keeping any property a branch adds
/// as an optional one.
fn flatten(top: &mut Map<String, Value>) {
    let mut extra = Map::new();
    for word in COMBINATORS {
        // An `if` only tests properties and a `not` only rules them out,
        // so neither declares one.
        if let Some(removed) = top.remove(word).filter(|_| !matches!(word, "if" | "not")) {
            collect_properties(&removed, &mut extra);
        }
    }
    let properties = top
        .entry("properties")
        .or_insert_with(|| Value::Object(Map::new()));
    if let Value::Object(properties) = properties {
        for (name, schema) in extra {
            properties.entry(name).or_insert(schema);
        }
    }
}

/// Properties a combinator's branches declare with a schema of their own
/// (not the conditions an `if` tests, which only narrow existing ones).
fn collect_properties(value: &Value, out: &mut Map<String, Value>) {
    match value {
        Value::Array(branches) => branches.iter().for_each(|b| collect_properties(b, out)),
        Value::Object(branch) => {
            if let Some(Value::Object(properties)) = branch.get("properties") {
                for (name, schema) in properties {
                    out.entry(name.clone()).or_insert_with(|| schema.clone());
                }
            }
            for word in ["oneOf", "anyOf", "allOf"] {
                if let Some(nested) = branch.get(word) {
                    collect_properties(nested, out);
                }
            }
        }
        _ => {}
    }
}
