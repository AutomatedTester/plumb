//! MCP tool definitions generated from the protocol schema.

use plumb_protocol::protocol::Method;
use serde_json::Value;

/// The input schema of the tool for `method`.
pub fn input_schema(_method: Method) -> Value {
    Value::Null
}

/// The output schema of the tool for `method`.
pub fn output_schema(_method: Method) -> Value {
    Value::Null
}

/// Every tool, as `tools/list` lists it.
pub fn tools() -> Vec<Value> {
    Vec::new()
}
