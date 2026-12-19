//! Every example under `spec/examples` must validate against its schema
//! definition and survive a round trip through the Rust types unchanged.
//! Every example under `spec/examples/invalid` must be rejected.

use std::path::{Path, PathBuf};

use plumb_protocol::{
    protocol::{
        ActPerformResult, AssertHistoryParams, Locator, Node, ProbeCommand, ProbeMessage, Request,
        Response, RunResult, TreeDiff, TreeGetResult,
    },
    timeline::{Event, Run},
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

fn spec_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec")
}

fn read_json(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Serves the two spec files from disk so cross-file `$ref`s resolve offline.
struct SpecFiles;

impl jsonschema::Retrieve for SpecFiles {
    fn retrieve(
        &self,
        uri: &jsonschema::Uri<String>,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let file = uri
            .as_str()
            .strip_prefix("https://plumb.dev/spec/")
            .ok_or_else(|| format!("unknown schema {}", uri.as_str()))?;
        Ok(read_json(&spec_dir().join(file)))
    }
}

fn validator(schema: &str, def: &str) -> jsonschema::Validator {
    let root = serde_json::json!({
        "$ref": format!("https://plumb.dev/spec/{schema}.schema.json#/$defs/{def}")
    });
    jsonschema::options()
        .with_retriever(SpecFiles)
        .build(&root)
        .unwrap_or_else(|e| panic!("cannot build validator for {schema}#{def}: {e}"))
}

fn roundtrip_as<T: Serialize + DeserializeOwned>(value: &Value) -> Value {
    let typed: T = serde_json::from_value(value.clone()).expect("deserialize into Rust type");
    serde_json::to_value(typed).expect("serialize back to JSON")
}

fn roundtrip(def: &str, value: &Value) -> Value {
    match def {
        "Request" => roundtrip_as::<Request>(value),
        "Response" => roundtrip_as::<Response>(value),
        "Locator" => roundtrip_as::<Locator>(value),
        "Node" => roundtrip_as::<Node>(value),
        "TreeDiff" => roundtrip_as::<TreeDiff>(value),
        "ProbeMessage" => roundtrip_as::<ProbeMessage>(value),
        "ProbeCommand" => roundtrip_as::<ProbeCommand>(value),
        "ActPerformResult" => roundtrip_as::<ActPerformResult>(value),
        "TreeGetResult" => roundtrip_as::<TreeGetResult>(value),
        "AssertHistoryParams" => roundtrip_as::<AssertHistoryParams>(value),
        "RunResult" => roundtrip_as::<RunResult>(value),
        "Event" => roundtrip_as::<Event>(value),
        "Run" => roundtrip_as::<Run>(value),
        other => panic!("no Rust type registered for {other}; add it to roundtrip()"),
    }
}

fn examples(dir: &Path) -> Vec<(String, Value, PathBuf)> {
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .map(|p| {
            let file = p.file_name().unwrap().to_string_lossy().to_string();
            (file, read_json(&p), p)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(!out.is_empty(), "no examples in {}", dir.display());
    out
}

fn check_valid(schema: &str) {
    for (file, value, _) in examples(&spec_dir().join("examples").join(schema)) {
        let def = file.split('.').next().unwrap();
        let v = validator(schema, def);
        let errors: Vec<String> = v.iter_errors(&value).map(|e| e.to_string()).collect();
        assert!(errors.is_empty(), "{schema}/{file} is invalid: {errors:#?}");
        assert_eq!(roundtrip(def, &value), value, "{schema}/{file} changed in a round trip");
    }
}

#[test]
fn protocol_examples_are_valid_and_round_trip() {
    check_valid("protocol");
}

#[test]
fn timeline_examples_are_valid_and_round_trip() {
    check_valid("timeline");
}

#[test]
fn invalid_examples_are_rejected() {
    for (file, value, _) in examples(&spec_dir().join("examples/invalid")) {
        let mut parts = file.split('.');
        let (schema, def) = (parts.next().unwrap(), parts.next().unwrap());
        assert!(
            !validator(schema, def).is_valid(&value),
            "invalid/{file} should be rejected by {schema}#{def}"
        );
    }
}
