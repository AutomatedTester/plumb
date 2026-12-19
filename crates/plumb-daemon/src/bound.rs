//! Byte budgets: every reply that can grow is cut to fit, and says where to
//! drill in for the rest.

use plumb_protocol::{protocol::Node, timeline::Event};

/// The budget for a reply whose call gave no `max_bytes`.
pub const DEFAULT_MAX_BYTES: u64 = 256 * 1024;

const PREFIX: &str = "h:";
const ENCODED: &str = "h:x.";

fn plain(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with("x.")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The handle for a node whose children were cut. Ids that the handle
/// pattern allows are used as they are; others are hex-encoded.
pub fn handle_for(node_id: &str) -> String {
    if plain(node_id) {
        format!("{PREFIX}{node_id}")
    } else {
        let hex: String = node_id.bytes().map(|b| format!("{b:02x}")).collect();
        format!("{ENCODED}{hex}")
    }
}

/// The node id a handle refers to, or `None` if it is not one of ours.
pub fn node_for_handle(handle: &str) -> Option<String> {
    if let Some(hex) = handle.strip_prefix(ENCODED) {
        if hex.len() % 2 != 0 {
            return None;
        }
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
            .collect::<Option<Vec<u8>>>()?;
        return String::from_utf8(bytes).ok();
    }
    let id = handle.strip_prefix(PREFIX)?;
    plain(id).then(|| id.to_string())
}

/// The subtree rooted at `id`, if the tree has one.
pub fn find<'a>(root: &'a Node, id: &str) -> Option<&'a Node> {
    if root.id == id {
        return Some(root);
    }
    root.children.iter().find_map(|c| find(c, id))
}

fn size(node: &Node) -> u64 {
    serde_json::to_string(node).map_or(0, |s| s.len() as u64)
}

fn height(node: &Node) -> u64 {
    node.children
        .iter()
        .map(|c| 1 + height(c))
        .max()
        .unwrap_or(0)
}

/// Copies `node` down to `depth` levels, recording a handle for every node
/// whose children were dropped.
fn cut(node: &Node, depth: u64, handles: &mut Vec<String>) -> Node {
    let mut copy = Node {
        children: Vec::new(),
        ..node.clone()
    };
    if depth == 0 {
        if !node.children.is_empty() {
            handles.push(handle_for(&node.id));
        }
    } else {
        copy.children = node
            .children
            .iter()
            .map(|c| cut(c, depth - 1, handles))
            .collect();
    }
    copy
}

/// A tree cut to `depth` levels and then to `max_bytes`: the deepest depth
/// that fits is kept. The root alone is returned even if it does not fit,
/// so a reply always makes progress. Returns the tree, its size in bytes
/// and the handles of every node whose children were cut.
pub fn tree(root: &Node, depth: Option<u64>, max_bytes: Option<u64>) -> (Node, u64, Vec<String>) {
    let budget = max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
    let mut depth = depth.unwrap_or(u64::MAX).min(height(root));
    loop {
        let mut handles = Vec::new();
        let node = cut(root, depth, &mut handles);
        let bytes = size(&node);
        if bytes <= budget || depth == 0 {
            return (node, bytes, handles);
        }
        depth -= 1;
    }
}

/// As many events as fit in `max_bytes`, counted as the JSON array they are
/// sent in, and the seq to continue from if any were left out. At least one
/// event is always returned, so paging always makes progress.
pub fn events(all: Vec<Event>, max_bytes: Option<u64>) -> (Vec<Event>, u64, Option<u64>) {
    let budget = max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
    let mut bytes = 2; // "[" and "]"
    let mut kept = Vec::new();
    let mut next = None;
    for event in all {
        let len = serde_json::to_string(&event).map_or(0, |s| s.len() as u64);
        let add = len + u64::from(!kept.is_empty()); // the comma
        if !kept.is_empty() && bytes + add > budget {
            next = Some(event.seq);
            break;
        }
        bytes += add;
        kept.push(event);
    }
    (kept, bytes, next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_ids_cannot_be_mistaken_for_encoded_ones() {
        let h = handle_for("x.6869");
        assert_eq!(node_for_handle(&h).as_deref(), Some("x.6869"));
    }
}
