//! The names a reference may use, read from the protocol's schema.

use std::collections::{BTreeMap, BTreeSet};

use plumb_protocol::{
    protocol::Method,
    validate::{self, PROTOCOL_SCHEMA, SERVICES_SCHEMA, TIMELINE_SCHEMA, WORLD_SCHEMA},
};
use serde_json::Value;

const PROTOCOL: &str = "protocol.schema.json";

/// Enums whose values are never written out as a whole code span.
const RESERVED: [&str; 3] = ["Capability", "ErrorKind", "GapList"];

/// The protocol's schema, and those it refers to.
pub struct Protocol {
    files: BTreeMap<&'static str, Value>,
}

/// A place in a schema: the file it is in, and the subschema.
type Node<'a> = (&'a str, &'a Value);

impl Protocol {
    /// The protocol this Plumb was built with.
    pub fn current() -> Protocol {
        Protocol::new(serde_json::from_str(PROTOCOL_SCHEMA).expect("the schema is JSON"))
    }

    /// A protocol with `schema` in place of `spec/protocol.schema.json`.
    pub fn new(schema: Value) -> Protocol {
        let parse = |text: &str| serde_json::from_str(text).expect("the schemas are JSON");
        Protocol {
            files: BTreeMap::from([
                (PROTOCOL, schema),
                ("timeline.schema.json", parse(TIMELINE_SCHEMA)),
                ("world.schema.json", parse(WORLD_SCHEMA)),
                ("services.schema.json", parse(SERVICES_SCHEMA)),
            ]),
        }
    }

    fn def<'a>(&'a self, file: &'a str, name: &str) -> Option<Node<'a>> {
        self.files.get(file)?["$defs"].get(name).map(|v| (file, v))
    }

    /// The methods the schema has.
    pub fn methods(&self) -> Vec<&str> {
        self.def(PROTOCOL, "Method")
            .and_then(|(_, m)| m["enum"].as_array())
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    }

    pub fn method(&self, name: &str) -> Result<Method, String> {
        if self.methods().contains(&name) {
            if let Ok(method) = serde_json::from_value(Value::from(name)) {
                return Ok(method);
            }
        }
        Err(format!("the protocol has no method {name}"))
    }

    /// Checks that `path` is a param of `method`, or inside one.
    pub fn param(&self, method: Method, path: &str) -> Result<(), String> {
        let root = method.params_def().and_then(|d| self.def(PROTOCOL, d));
        self.walk(root, path)
            .map(|_| ())
            .map_err(|(at, known)| missing(&format!("{}'s params", method.as_str()), at, &known))
    }

    /// Checks that `path` is in the result of the method, or in the
    /// definition, that `of` names.
    pub fn field(&self, of: &str, path: &str) -> Result<(), String> {
        let root = match self.method(of) {
            Ok(method) => method.result_def().and_then(|d| self.def(PROTOCOL, d)),
            Err(e) => Some(self.def(PROTOCOL, of).ok_or(e)?),
        };
        self.walk(root, path)
            .map(|_| ())
            .map_err(|(at, known)| missing(of, at, &known))
    }

    /// Checks that `value` is one of an enum or constant's: of a
    /// definition, or of `path` in a method's params or result.
    pub fn value(&self, of: &str, path: Option<&str>, value: &str) -> Result<(), String> {
        let nodes = match path {
            None => vec![self
                .def(PROTOCOL, of)
                .ok_or_else(|| format!("the protocol has no definition {of}"))?],
            Some(path) => {
                let method = self.method(of)?;
                let found: Vec<Node> = [method.params_def(), method.result_def()]
                    .into_iter()
                    .flatten()
                    .filter_map(|d| self.walk(self.def(PROTOCOL, d), path).ok())
                    .flatten()
                    .collect();
                if found.is_empty() {
                    return Err(format!("{of} has no param or field {path}"));
                }
                found
            }
        };
        let values = self.values(nodes);
        if values.contains(value) {
            return Ok(());
        }
        let place = path.map_or(of.to_string(), |p| format!("{of}'s {p}"));
        Err(format!(
            "{place} is never {value:?}; it is {}",
            list(values.iter().copied())
        ))
    }

    /// Checks a call's params. A string that is all `<word>` stands for any
    /// value.
    pub fn call(&self, method: Method, params: &Value) -> Result<(), String> {
        let Some(given) = params.as_object() else {
            return Err("a call's params are one JSON object".into());
        };
        for name in given.keys() {
            self.param(method, name)?;
        }
        let Some(def) = method.params_def() else {
            return Ok(());
        };
        let mut open = Vec::new();
        placeholders(params, String::new(), &mut open);
        let validator = validate::validator(validate::Schema::Protocol, def)?;
        let errors: Vec<String> = validator
            .iter_errors(params)
            .filter(|e| !open.contains(&e.instance_path().to_string()))
            .map(|e| e.to_string())
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "{} would refuse this: {}",
                method.as_str(),
                errors.join("; ")
            ))
        }
    }

    /// Whether the CLI takes `param` as text, not JSON (`plumb` reads it
    /// from the schema the same way).
    pub fn is_text(&self, method: Method, param: &str) -> bool {
        let root = method.params_def().and_then(|d| self.def(PROTOCOL, d));
        self.walk(root, param).is_ok_and(|nodes| {
            nodes.iter().any(|(_, s)| {
                s["type"] == "string"
                    || s["const"].is_string()
                    || s["enum"]
                        .as_array()
                        .is_some_and(|v| v.iter().all(Value::is_string))
            })
        })
    }

    /// Names that need a reference when they are all of a code span: each
    /// param, its option, and each value of the reserved enums.
    pub fn reserved(&self) -> BTreeMap<String, String> {
        let mut names = BTreeMap::new();
        for name in RESERVED {
            for value in self.values(self.def(PROTOCOL, name).into_iter().collect()) {
                names.insert(value.to_string(), format!("{{{{value {name} {value}}}}}"));
            }
        }
        for name in self.methods() {
            let Ok(method) = self.method(name) else {
                continue;
            };
            let root = method.params_def().and_then(|d| self.def(PROTOCOL, d));
            for (_, node) in root.into_iter().flat_map(|n| self.expand(n)) {
                for param in node["properties"]
                    .as_object()
                    .into_iter()
                    .flat_map(|p| p.keys())
                {
                    let reference = format!("{{{{param {name} {param}}}}}");
                    names.insert(option(param), reference.clone());
                    names.entry(param.clone()).or_insert(reference);
                }
            }
        }
        names
    }

    fn values<'a>(&'a self, nodes: Vec<Node<'a>>) -> BTreeSet<&'a str> {
        nodes
            .into_iter()
            .flat_map(|n| self.expand(n))
            .flat_map(|(_, node)| {
                node["enum"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .chain(node.get("const"))
                    .filter_map(Value::as_str)
            })
            .collect()
    }

    /// Follows a dotted path from `root`. On failure, the step that is not
    /// there and what is.
    fn walk<'a, 'p>(
        &'a self,
        root: Option<Node<'a>>,
        path: &'p str,
    ) -> Result<Vec<Node<'a>>, (&'p str, Vec<&'a str>)> {
        let mut nodes: Vec<Node> = root.into_iter().flat_map(|n| self.expand(n)).collect();
        for step in path.split('.') {
            let next: Vec<Node> = nodes
                .iter()
                .filter_map(|(file, node)| node["properties"].get(step).map(|v| (*file, v)))
                .flat_map(|n| self.expand(n))
                .collect();
            if next.is_empty() {
                let known = nodes
                    .iter()
                    .filter_map(|(_, node)| node["properties"].as_object())
                    .flat_map(|p| p.keys().map(String::as_str))
                    .collect();
                return Err((step, known));
            }
            nodes = next;
        }
        Ok(nodes)
    }

    /// The node, what it refers to, its combinators' branches and its
    /// items, all the way down to objects and plain values.
    fn expand<'a>(&'a self, node: Node<'a>) -> Vec<Node<'a>> {
        let mut found: Vec<Node> = Vec::new();
        let mut queue = vec![node];
        while let Some((file, node)) = queue.pop() {
            if found.iter().any(|(_, seen)| std::ptr::eq(*seen, node)) {
                continue;
            }
            found.push((file, node));
            if let Some(reference) = node["$ref"].as_str() {
                let (target, pointer) = reference.split_once('#').unwrap_or((reference, ""));
                let target = if target.is_empty() { file } else { target };
                let name = pointer.trim_start_matches("/$defs/");
                queue.extend(self.def(target, name));
            }
            for word in ["oneOf", "anyOf", "allOf"] {
                let branches = node[word].as_array().into_iter().flatten();
                queue.extend(branches.map(|b| (file, b)));
            }
            for word in ["then", "else", "items"] {
                queue.extend(node.get(word).map(|b| (file, b)));
            }
        }
        found
    }
}

/// A param as the CLI's option.
pub fn option(param: &str) -> String {
    format!("--{}", param.replace('_', "-"))
}

/// Whether `text` is a placeholder: `<` and `>` around a word.
pub fn is_placeholder(text: &str) -> bool {
    text.strip_prefix('<')
        .and_then(|t| t.strip_suffix('>'))
        .is_some_and(|word| {
            !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_- ".contains(c))
        })
}

/// The JSON pointers of the placeholders in `value`.
fn placeholders(value: &Value, at: String, found: &mut Vec<String>) {
    match value {
        Value::String(text) if is_placeholder(text) => found.push(at),
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                placeholders(item, format!("{at}/{i}"), found);
            }
        }
        Value::Object(map) => {
            for (name, item) in map {
                placeholders(item, format!("{at}/{name}"), found);
            }
        }
        _ => {}
    }
}

fn missing(of: &str, step: &str, known: &[&str]) -> String {
    let known: BTreeSet<&str> = known.iter().copied().collect();
    format!("{of} has no {step} there; it has {}", list(known))
}

fn list<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.into_iter().collect();
    if names.is_empty() {
        "nothing".into()
    } else {
        names.join(", ")
    }
}
