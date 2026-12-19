//! Content-addressed storage: each distinct body is kept once, by its
//! SHA-256, however many events or runs refer to it.

use std::path::PathBuf;

use plumb_protocol::tool::{ToolError, ToolResult};

use crate::Hash;

/// Blobs on disk under `<root>/sha256/<hex>`.
#[derive(Debug, Clone)]
pub struct BlobStore {
    #[allow(dead_code)]
    root: PathBuf,
}

const NI: ToolError = ToolError::NotImplemented("timeline blob store");

impl BlobStore {
    pub fn open(root: impl Into<PathBuf>) -> ToolResult<Self> {
        Ok(Self { root: root.into() })
    }

    /// Stores `bytes` unless an identical blob is already there.
    pub fn put(&self, _bytes: &[u8]) -> ToolResult<Hash> {
        Err(NI)
    }

    pub fn get(&self, _hash: &Hash) -> ToolResult<Vec<u8>> {
        Err(NI)
    }

    pub fn contains(&self, _hash: &Hash) -> ToolResult<bool> {
        Err(NI)
    }

    /// How many distinct blobs are stored.
    pub fn len(&self) -> ToolResult<usize> {
        Err(NI)
    }

    pub fn is_empty(&self) -> ToolResult<bool> {
        Ok(self.len()? == 0)
    }
}
