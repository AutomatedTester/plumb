//! Validates JSON against a definition in the spec's schemas.
//!
//! The schemas are compiled into the binary, so validation works offline and
//! from any working directory.

use serde_json::Value;

pub const PROTOCOL_SCHEMA: &str = include_str!("../../../spec/protocol.schema.json");
pub const TIMELINE_SCHEMA: &str = include_str!("../../../spec/timeline.schema.json");
pub const WORLD_SCHEMA: &str = include_str!("../../../spec/world.schema.json");
pub const SERVICES_SCHEMA: &str = include_str!("../../../spec/services.schema.json");
pub const COMPONENTS_SCHEMA: &str = include_str!("../../../spec/components.schema.json");
pub const SKILLS_SCHEMA: &str = include_str!("../../../spec/skills.schema.json");
pub const PERFORMANCE_SCHEMA: &str = include_str!("../../../spec/performance.schema.json");

const BASE: &str = "https://spul.dev/spec/";

/// Which schema file a definition lives in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Schema {
    Protocol,
    Timeline,
    World,
    Services,
    Components,
    Skills,
    Performance,
}

impl Schema {
    pub fn file(self) -> &'static str {
        match self {
            Schema::Protocol => "protocol.schema.json",
            Schema::Timeline => "timeline.schema.json",
            Schema::World => "world.schema.json",
            Schema::Services => "services.schema.json",
            Schema::Components => "components.schema.json",
            Schema::Skills => "skills.schema.json",
            Schema::Performance => "performance.schema.json",
        }
    }

    fn source(self) -> &'static str {
        match self {
            Schema::Protocol => PROTOCOL_SCHEMA,
            Schema::Timeline => TIMELINE_SCHEMA,
            Schema::World => WORLD_SCHEMA,
            Schema::Services => SERVICES_SCHEMA,
            Schema::Components => COMPONENTS_SCHEMA,
            Schema::Skills => SKILLS_SCHEMA,
            Schema::Performance => PERFORMANCE_SCHEMA,
        }
    }

    pub fn parse(name: &str) -> Option<Schema> {
        match name {
            "protocol" => Some(Schema::Protocol),
            "timeline" => Some(Schema::Timeline),
            "world" => Some(Schema::World),
            "services" => Some(Schema::Services),
            "components" => Some(Schema::Components),
            "skills" => Some(Schema::Skills),
            "performance" => Some(Schema::Performance),
            _ => None,
        }
    }
}

struct Embedded;

impl jsonschema::Retrieve for Embedded {
    fn retrieve(
        &self,
        uri: &jsonschema::Uri<String>,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let schema = match uri.as_str().strip_prefix(BASE) {
            Some("protocol.schema.json") => Schema::Protocol,
            Some("timeline.schema.json") => Schema::Timeline,
            Some("world.schema.json") => Schema::World,
            Some("services.schema.json") => Schema::Services,
            Some("components.schema.json") => Schema::Components,
            Some("skills.schema.json") => Schema::Skills,
            Some("performance.schema.json") => Schema::Performance,
            _ => return Err(format!("unknown schema {}", uri.as_str()).into()),
        };
        Ok(serde_json::from_str(schema.source())?)
    }
}

/// A validator for one `$defs` entry, such as `(Schema::Protocol, "Node")`.
pub fn validator(schema: Schema, def: &str) -> Result<jsonschema::Validator, String> {
    let root = serde_json::json!({ "$ref": format!("{BASE}{}#/$defs/{def}", schema.file()) });
    jsonschema::options()
        .with_retriever(Embedded)
        .build(&root)
        .map_err(|e| format!("cannot build validator for {}#{def}: {e}", schema.file()))
}

/// Every validation error for `value`, as readable strings. Empty means valid.
pub fn errors(schema: Schema, def: &str, value: &Value) -> Vec<String> {
    match validator(schema, def) {
        Ok(v) => v
            .iter_errors(value)
            .map(|e| format!("{}: {e}", e.instance_path()))
            .collect(),
        Err(e) => vec![e],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_a_valid_locator_and_rejects_a_positional_one() {
        let ok = serde_json::json!({"role": "button", "name": "Pay"});
        let bad = serde_json::json!({"role": "button", "nth": 2});
        assert!(errors(Schema::Protocol, "Locator", &ok).is_empty());
        assert!(!errors(Schema::Protocol, "Locator", &bad).is_empty());
    }

    #[test]
    fn the_world_schema_is_embedded() {
        let ok = serde_json::json!({"pass_through": ["localhost:*"]});
        let bad = serde_json::json!({"pass_through": ["http://localhost/"]});
        assert!(errors(Schema::World, "World", &ok).is_empty());
        assert!(!errors(Schema::World, "World", &bad).is_empty());
        assert_eq!(Schema::parse("world"), Some(Schema::World));
    }

    #[test]
    fn the_services_schema_is_embedded() {
        let ok = serde_json::json!({"start": ["node", "s.js"], "runtime": "node", "port": 4001});
        let bad = serde_json::json!({"start": "node s.js", "runtime": "node", "port": 4001});
        assert!(errors(Schema::Services, "Service", &ok).is_empty());
        assert!(!errors(Schema::Services, "Service", &bad).is_empty());
        assert_eq!(Schema::parse("services"), Some(Schema::Services));
    }

    #[test]
    fn unknown_definitions_are_reported_not_ignored() {
        assert!(!errors(Schema::Protocol, "NoSuchDef", &Value::Null).is_empty());
    }
}
