//! Content-addressed storage: each distinct body is kept once, by its
//! SHA-256, however many events or runs refer to it.

use std::{fs, io, path::PathBuf};

use plumb_protocol::tool::{ToolError, ToolResult};
use sha2::{Digest, Sha256};

use crate::{store::internal, Hash};

/// Blobs on disk under `<root>/sha256/<hex>`.
#[derive(Debug, Clone)]
pub struct BlobStore {
    root: PathBuf,
}

impl Hash {
    /// The SHA-256 of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        let digest = Sha256::digest(bytes);
        let mut s = String::with_capacity(7 + 64);
        s.push_str("sha256:");
        for b in digest {
            s.push_str(&format!("{b:02x}"));
        }
        Self(s)
    }

    /// The hex digest, if this is a well-formed `sha256:<64 hex>` hash.
    pub fn hex(&self) -> ToolResult<&str> {
        self.0
            .strip_prefix("sha256:")
            .filter(|h| h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .ok_or_else(|| ToolError::Internal(format!("malformed blob hash {:?}", self.0)))
    }
}

impl BlobStore {
    pub fn open(root: impl Into<PathBuf>) -> ToolResult<Self> {
        let root = root.into();
        fs::create_dir_all(root.join("sha256")).map_err(internal("create blob store"))?;
        Ok(Self { root })
    }

    /// The directory the blobs live in.
    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    fn path(&self, hash: &Hash) -> ToolResult<PathBuf> {
        Ok(self.root.join("sha256").join(hash.hex()?))
    }

    /// Stores `bytes` unless an identical blob is already there.
    pub fn put(&self, bytes: &[u8]) -> ToolResult<Hash> {
        let hash = Hash::of(bytes);
        let path = self.path(&hash)?;
        // Trust a stored blob only if its size is right: a power loss
        // between rename and writeback can leave an empty file behind.
        if fs::metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64) {
            // Mark it as written now, so pruning never takes a blob that a
            // run is about to name.
            let touched = fs::File::options()
                .append(true)
                .open(&path)
                .and_then(|f| f.set_modified(std::time::SystemTime::now()));
            // If it went in the meantime, store it again below.
            if touched.is_ok() {
                return Ok(hash);
            }
        }
        // Write beside the target, sync, and rename, so a reader never sees
        // a partial blob and concurrent writers of the same bytes agree.
        write_atomic(&self.root, &path, bytes, "store blob")?;
        Ok(hash)
    }

    pub fn get(&self, hash: &Hash) -> ToolResult<Vec<u8>> {
        let path = self.path(hash)?;
        fs::read(&path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => ToolError::Internal(format!("no blob {}", hash.0)),
            _ => ToolError::Internal(format!("read blob {}: {e}", hash.0)),
        })
    }

    pub fn contains(&self, hash: &Hash) -> ToolResult<bool> {
        Ok(self.path(hash)?.is_file())
    }

    /// How many distinct blobs are stored.
    pub fn len(&self) -> ToolResult<usize> {
        let entries = fs::read_dir(self.root.join("sha256")).map_err(internal("list blobs"))?;
        Ok(entries.filter(|e| e.is_ok()).count())
    }

    pub fn is_empty(&self) -> ToolResult<bool> {
        Ok(self.len()? == 0)
    }
}

/// Writes `bytes` to `path` through a synced temporary file in `dir` and a
/// rename, so `path` holds the old contents or all of the new.
pub(crate) fn write_atomic(
    dir: &std::path::Path,
    path: &std::path::Path,
    bytes: &[u8],
    doing: &'static str,
) -> ToolResult<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp_dir = dir.join("tmp");
    fs::create_dir_all(&tmp_dir).map_err(internal(doing))?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp = tmp_dir.join(format!(
        "{}-{nanos}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(internal(doing))
}
