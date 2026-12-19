//! Failures of Plumb itself. A tool error is neither a pass nor a fail.

use crate::protocol::{Error, ErrorKind};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ToolError {
    /// A stub that a workstream has not filled in yet.
    #[error("{0} is not implemented yet")]
    NotImplemented(&'static str),
    #[error("{0}")]
    Internal(String),
}

pub type ToolResult<T> = Result<T, ToolError>;

impl From<ToolError> for Error {
    fn from(e: ToolError) -> Self {
        let kind = match e {
            ToolError::NotImplemented(_) => ErrorKind::NotImplemented,
            ToolError::Internal(_) => ErrorKind::ToolError,
        };
        Error::new(kind, e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_implemented_maps_to_its_own_error_kind() {
        let e: Error = ToolError::NotImplemented("tree.get").into();
        assert_eq!(e.data.kind, ErrorKind::NotImplemented);
        assert_eq!(e.message, "tree.get is not implemented yet");
    }

    #[test]
    fn internal_failures_are_tool_errors() {
        let e: Error = ToolError::Internal("browser crashed".into()).into();
        assert_eq!(e.data.kind, ErrorKind::ToolError);
        assert_eq!(e.code, -32000);
    }
}
