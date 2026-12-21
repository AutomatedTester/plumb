//! Byte budgets: every reply that can grow is cut to fit, and says where to
//! drill in for the rest.

use plumb_protocol::protocol::{Node, TreeGetResult};
use serde_json::Value;

/// The budget for a reply whose call gave no `max_bytes`.
pub const DEFAULT_MAX_BYTES: u64 = 256 * 1024;

/// Marks a hex-encoded node id.
const HEX: &str = "x.";

fn plain(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with(HEX)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub(crate) fn encode(id: &str) -> String {
    if plain(id) {
        id.to_string()
    } else {
        let hex: String = id.bytes().map(|b| format!("{b:02x}")).collect();
        format!("{HEX}{hex}")
    }
}

pub(crate) fn decode(part: &str) -> Option<String> {
    let Some(hex) = part.strip_prefix(HEX) else {
        return plain(part).then(|| part.to_string());
    };
    if hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    String::from_utf8(bytes).ok()
}

/// The subtree rooted at `id`, if the tree has one.
pub fn find<'a>(root: &'a Node, id: &str) -> Option<&'a Node> {
    if root.id == id {
        return Some(root);
    }
    root.children.iter().find_map(|c| find(c, id))
}

/// The length of a reply that reports its own length: `render(n)` is the
/// reply with `bytes` set to `n`.
pub(crate) fn self_sized(render: impl Fn(u64) -> usize) -> u64 {
    let mut n = render(0) as u64;
    loop {
        let len = render(n) as u64;
        if len == n {
            return n;
        }
        n = len;
    }
}

/// Makes the handle for a node's children from an offset on.
pub type Mk<'a> = dyn Fn(&str, usize) -> String + 'a;

pub(crate) fn height(node: &Node) -> u64 {
    node.children
        .iter()
        .map(|c| 1 + height(c))
        .max()
        .unwrap_or(0)
}

/// Copies `node` down to `depth` levels, recording a handle for every node
/// whose children were dropped.
pub(crate) fn cut(node: &Node, depth: u64, handles: &mut Vec<String>, mk: &Mk) -> Node {
    let mut copy = Node {
        children: Vec::new(),
        ..node.clone()
    };
    if depth == 0 {
        if !node.children.is_empty() {
            handles.push(mk(&node.id, 0));
        }
    } else {
        copy.children = node
            .children
            .iter()
            .map(|c| cut(c, depth - 1, handles, mk))
            .collect();
    }
    copy
}

fn tree_result(version: u64, root: Node, handles: Vec<String>) -> TreeGetResult {
    let mut result = TreeGetResult {
        version,
        root,
        bytes: 0,
        handles,
    };
    result.bytes = self_sized(|n| {
        let probe = TreeGetResult {
            bytes: n,
            ..result.clone()
        };
        serde_json::to_string(&probe).map_or(0, |s| s.len())
    });
    result
}

/// A `tree.get` reply for `start`, whose children are taken from `offset`
/// on, cut so the whole reply fits `max_bytes`.
///
/// The deepest cut that fits wins. If not even its direct children fit, as
/// many of them as fit are sent without their own children, and a handle
/// continues from the first one left out. At least one child is always
/// sent, so following handles always reaches every node.
/// Handles are made by `mk`.
pub fn tree_with(
    version: u64,
    start: &Node,
    offset: usize,
    depth: Option<u64>,
    max_bytes: Option<u64>,
    mk: &Mk,
) -> TreeGetResult {
    let budget = max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
    let node = Node {
        children: start.children.iter().skip(offset).cloned().collect(),
        ..start.clone()
    };
    let mut depth = depth.unwrap_or(u64::MAX).min(height(&node));
    loop {
        let mut handles = Vec::new();
        let root = cut(&node, depth, &mut handles, mk);
        if depth == 0 && offset > 0 {
            // The root's own handle must keep the offset it was asked at.
            for h in handles.iter_mut() {
                *h = mk(&start.id, offset);
            }
        }
        let result = tree_result(version, root, handles);
        if result.bytes <= budget || depth == 0 {
            return result;
        }
        if depth == 1 {
            return page_children(version, &node, start, offset, budget, mk);
        }
        depth -= 1;
    }
}

/// `node` with as many direct children (each without its own children) as
/// fit, and a handle to continue from the first one left out.
fn page_children(
    version: u64,
    node: &Node,
    start: &Node,
    offset: usize,
    budget: u64,
    mk: &Mk,
) -> TreeGetResult {
    let total = node.children.len();
    let build = |count: usize| {
        let mut handles = Vec::new();
        let children = node.children[..count]
            .iter()
            .map(|c| cut(c, 0, &mut handles, mk))
            .collect();
        if count < total {
            handles.push(mk(&start.id, offset + count));
        }
        let root = Node {
            children,
            ..node.clone()
        };
        tree_result(version, root, handles)
    };
    let mut best = build(1);
    for count in 2..=total {
        let next = build(count);
        if next.bytes > budget {
            break;
        }
        best = next;
    }
    best
}

/// The length of `value` as JSON.
pub fn len(value: &impl serde::Serialize) -> u64 {
    serde_json::to_string(value).map_or(0, |s| s.len() as u64)
}

/// How many leading items of each list fit in `budget`, in order: once a
/// list is cut, the lists after it keep nothing. `frame` is the reply's
/// length with every list empty and every other field at its longest, and
/// each list with items is allowed one handle of up to `handle` bytes. At
/// least one item is kept, so following handles always makes progress.
pub fn plan(frame: u64, lists: &[&[Value]], handle: u64, budget: u64) -> Vec<usize> {
    let cuts = lists.iter().filter(|l| !l.is_empty()).count() as u64;
    // Each handle is quoted and, past the first, follows a comma.
    let mut used = frame + cuts * (handle + 3);
    let mut kept = vec![0; lists.len()];
    'lists: for (i, list) in lists.iter().enumerate() {
        for item in list.iter() {
            let add = len(item) + u64::from(kept[i] > 0);
            if used + add > budget {
                break 'lists;
            }
            used += add;
            kept[i] += 1;
        }
    }
    if kept.iter().all(|&k| k == 0) {
        if let Some(i) = lists.iter().position(|l| !l.is_empty()) {
            kept[i] = 1;
        }
    }
    kept
}

/// Sets `reply`'s `bytes` to the length of the whole reply, `bytes`
/// included.
pub fn sized(reply: &mut Value) {
    let n = self_sized(|n| {
        let mut probe = reply.clone();
        probe["bytes"] = Value::from(n);
        probe.to_string().len()
    });
    reply["bytes"] = Value::from(n);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_ids_survive_encoding_whatever_they_hold() {
        for id in ["n1", "x.6869", "weird id/with:chars", "ünïcode", ""] {
            let part = encode(id);
            assert!(part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')));
            assert_eq!(decode(&part).as_deref(), Some(id));
        }
        assert_eq!(decode("x.zz"), None);
    }
}
