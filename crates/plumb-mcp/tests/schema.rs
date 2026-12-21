//! The tools come from the protocol schema: one per method, each with a
//! self-contained input and output schema that every MCP host can read.

use std::path::{Path, PathBuf};

use plumb_mcp::schema::{input_schema, output_schema, tools};
use plumb_protocol::protocol::Method;
use serde_json::{json, Value};

const COMBINATORS: [&str; 7] = ["oneOf", "anyOf", "allOf", "if", "then", "else", "not"];

fn examples() -> Vec<(String, Value)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/examples/protocol");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let name = path.file_name().unwrap().to_str().unwrap();
            let def = name.split('.').next().unwrap().to_string();
            let text = std::fs::read_to_string(&path).unwrap();
            (def, serde_json::from_str(&text).unwrap())
        })
        .collect()
}

/// Compiles a schema with no way to fetch anything, so any `$ref` it
/// cannot resolve on its own fails.
fn compile(schema: &Value) -> jsonschema::Validator {
    jsonschema::validator_for(schema).unwrap_or_else(|e| panic!("{e}: {schema:#}"))
}

fn refs(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, v) in map {
                match (key.as_str(), v) {
                    ("$ref", Value::String(r)) => out.push(r.clone()),
                    _ => refs(v, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| refs(v, out)),
        _ => {}
    }
}

#[test]
fn every_method_has_one_tool_named_for_it() {
    let tools = tools();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    let expected: Vec<String> = Method::ALL.iter().map(|m| m.mcp_tool()).collect();
    assert_eq!(names, expected);
    for (tool, method) in tools.iter().zip(Method::ALL) {
        assert_eq!(tool["inputSchema"], input_schema(method));
        assert_eq!(tool["outputSchema"], output_schema(method));
        let description = tool["description"].as_str().unwrap();
        assert!(
            description.contains(method.as_str()),
            "{}: {description}",
            method.as_str()
        );
    }
}

#[test]
fn every_schema_is_an_object_and_no_input_has_a_combinator_at_the_top() {
    for method in Method::ALL {
        for schema in [input_schema(method), output_schema(method)] {
            assert_eq!(schema["type"], "object", "{}: {schema:#}", method.as_str());
        }
        let schema = input_schema(method);
        {
            for word in COMBINATORS {
                assert!(
                    schema.get(word).is_none(),
                    "{} has {word} at the top",
                    method.as_str()
                );
            }
        }
    }
}

#[test]
fn every_schema_stands_alone() {
    for method in Method::ALL {
        for schema in [input_schema(method), output_schema(method)] {
            let mut found = Vec::new();
            refs(&schema, &mut found);
            for r in found {
                let name = r
                    .strip_prefix("#/$defs/")
                    .unwrap_or_else(|| panic!("{}: {r} is not local", method.as_str()));
                assert!(
                    schema["$defs"].get(name).is_some(),
                    "{}: {r} is not bundled",
                    method.as_str()
                );
            }
            compile(&schema);
        }
    }
}

#[test]
fn a_top_level_one_of_becomes_optional_properties() {
    let schema = input_schema(Method::ClockAdvance);
    let mut props: Vec<&String> = schema["properties"].as_object().unwrap().keys().collect();
    props.sort();
    assert_eq!(props, ["ms", "session", "to"]);
    assert_eq!(schema["required"], json!(["session"]));
    let v = compile(&schema);
    assert!(v.is_valid(&json!({"session": "s1", "ms": 5})));
    assert!(v.is_valid(&json!({"session": "s1", "to": "next_timer"})));
    assert!(!v.is_valid(&json!({"session": "s1", "seconds": 5})));
}

#[test]
fn an_if_then_else_becomes_optional_properties() {
    let schema = input_schema(Method::AppLifecycle);
    assert_eq!(schema["required"], json!(["session", "event"]));
    let v = compile(&schema);
    assert!(v.is_valid(&json!({"session": "s1", "event": "open_link", "url": "https://x"})));
    assert!(!v.is_valid(&json!({"session": "s1", "event": "shake"})));
}

#[test]
fn every_params_example_in_the_spec_fits_its_tool() {
    let mut checked = 0;
    for (def, example) in examples() {
        let (method, params) = if def == "Request" {
            let method: Method = serde_json::from_value(example["method"].clone()).unwrap();
            (method, example.get("params").cloned().unwrap_or(json!({})))
        } else {
            match Method::ALL
                .into_iter()
                .find(|m| m.params_def() == Some(&def))
            {
                Some(m) => (m, example),
                None => continue,
            }
        };
        let v = compile(&input_schema(method));
        let problems: Vec<String> = v.iter_errors(&params).map(|e| e.to_string()).collect();
        assert!(
            problems.is_empty(),
            "{def} for {}: {problems:?}",
            method.as_str()
        );
        checked += 1;
    }
    assert!(checked > 10, "only {checked} examples checked");
}

#[test]
fn every_result_example_in_the_spec_fits_its_tool() {
    let mut checked = 0;
    for (def, example) in examples() {
        for method in Method::ALL
            .into_iter()
            .filter(|m| m.result_def() == Some(&def))
        {
            let v = compile(&output_schema(method));
            let problems: Vec<String> = v.iter_errors(&example).map(|e| e.to_string()).collect();
            assert!(
                problems.is_empty(),
                "{def} for {}: {problems:?}",
                method.as_str()
            );
            checked += 1;
        }
    }
    assert!(checked > 10, "only {checked} examples checked");
}

#[test]
fn a_method_with_an_empty_result_outputs_an_empty_object() {
    let schema = output_schema(Method::SessionEnd);
    let v = compile(&schema);
    assert!(v.is_valid(&json!({})));
}

#[test]
fn an_output_schema_keeps_its_conditions() {
    // Only input schemas are flattened for hosts; outputs say exactly what
    // the daemon returns.
    let schema = output_schema(Method::TimelineDiverge);
    assert!(
        schema.get("if").is_some() || schema.get("allOf").is_some(),
        "{schema:#}"
    );
}
