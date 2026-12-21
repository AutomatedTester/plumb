//! Byte budgets: every reply that can grow is cut to fit, and says where to
//! drill in for the rest.

use plumb_protocol::{
    protocol::{Node, TimelineQueryResult, TreeGetResult},
    timeline::Event,
};

/// The budget for a reply whose call gave no `max_bytes`.
pub const DEFAULT_MAX_BYTES: u64 = 256 * 1024;

const PREFIX: &str = "h:";
/// Marks a hex-encoded node id.
const HEX: &str = "x.";
/// Marks a handle that continues a node's children from an offset.
const AT: &str = "at.";

fn plain(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with(HEX)
        && !id.starts_with(AT)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn encode(id: &str) -> String {
    if plain(id) {
        id.to_string()
    } else {
        let hex: String = id.bytes().map(|b| format!("{b:02x}")).collect();
        format!("{HEX}{hex}")
    }
}

fn decode(part: &str) -> Option<String> {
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

/// The handle for a node whose children were cut. Ids that the handle
/// pattern allows are used as they are; others are hex-encoded.
pub fn handle_for(node_id: &str) -> String {
    format!("{PREFIX}{}", encode(node_id))
}

/// The handle for the rest of a node's children, from `offset` on.
pub fn handle_at(node_id: &str, offset: usize) -> String {
    if offset == 0 {
        return handle_for(node_id);
    }
    format!("{PREFIX}{AT}{offset}.{}", encode(node_id))
}

/// The node id and child offset a handle refers to, or `None` if it is not
/// one of ours.
pub fn parse_handle(handle: &str) -> Option<(String, usize)> {
    let rest = handle.strip_prefix(PREFIX)?;
    match rest.strip_prefix(AT) {
        None => Some((decode(rest)?, 0)),
        Some(at) => {
            let (offset, part) = at.split_once('.')?;
            if offset.is_empty() || !offset.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some((decode(part)?, offset.parse().ok()?))
        }
    }
}

/// The node id a handle refers to, or `None` if it is not one of ours.
pub fn node_for_handle(handle: &str) -> Option<String> {
    parse_handle(handle).map(|(id, _)| id)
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
fn self_sized(render: impl Fn(u64) -> usize) -> u64 {
    let mut n = render(0) as u64;
    loop {
        let len = render(n) as u64;
        if len == n {
            return n;
        }
        n = len;
    }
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
pub fn tree(
    version: u64,
    start: &Node,
    offset: usize,
    depth: Option<u64>,
    max_bytes: Option<u64>,
) -> TreeGetResult {
    let budget = max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
    let node = Node {
        children: start.children.iter().skip(offset).cloned().collect(),
        ..start.clone()
    };
    let mut depth = depth.unwrap_or(u64::MAX).min(height(&node));
    loop {
        let mut handles = Vec::new();
        let root = cut(&node, depth, &mut handles);
        if depth == 0 && offset > 0 {
            // The root's own handle must keep the offset it was asked at.
            for h in handles.iter_mut() {
                *h = handle_at(&start.id, offset);
            }
        }
        let result = tree_result(version, root, handles);
        if result.bytes <= budget || depth == 0 {
            return result;
        }
        if depth == 1 {
            return page_children(version, &node, start, offset, budget);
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
) -> TreeGetResult {
    let total = node.children.len();
    let build = |count: usize| {
        let mut handles = Vec::new();
        let children = node.children[..count]
            .iter()
            .map(|c| cut(c, 0, &mut handles))
            .collect();
        if count < total {
            handles.push(handle_at(&start.id, offset + count));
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

fn events_result(events: Vec<Event>, next_seq: Option<u64>) -> TimelineQueryResult {
    let mut result = TimelineQueryResult {
        events,
        bytes: 0,
        next_seq,
        handles: None,
    };
    result.bytes = self_sized(|n| {
        let probe = TimelineQueryResult {
            bytes: n,
            ..result.clone()
        };
        serde_json::to_string(&probe).map_or(0, |s| s.len())
    });
    result
}

/// A `timeline.query` reply holding as many events as fit in `max_bytes`,
/// counting the whole reply, with the seq to continue from if any were left
/// out. At least one event is always sent, so paging always makes progress.
pub fn events(all: Vec<Event>, max_bytes: Option<u64>) -> TimelineQueryResult {
    let budget = max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
    // An upper bound on everything but the events themselves.
    let frame = serde_json::to_string(&TimelineQueryResult {
        events: vec![],
        bytes: u64::MAX,
        next_seq: Some(u64::MAX),
        handles: None,
    })
    .map_or(0, |s| s.len() as u64);
    let mut used = frame;
    let mut kept = Vec::new();
    let mut next = None;
    for event in all {
        let len = serde_json::to_string(&event).map_or(0, |s| s.len() as u64);
        let add = len + u64::from(!kept.is_empty()); // the comma
        if !kept.is_empty() && used + add > budget {
            next = Some(event.seq);
            break;
        }
        used += add;
        kept.push(event);
    }
    events_result(kept, next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_ids_cannot_be_mistaken_for_encoded_ones() {
        for id in ["x.6869", "at.3.n1"] {
            assert_eq!(node_for_handle(&handle_for(id)).as_deref(), Some(id));
        }
    }

    #[test]
    fn continuation_handles_carry_their_offset() {
        for id in ["list", "row/7", "at.1.x"] {
            let h = handle_at(id, 12);
            assert_eq!(parse_handle(&h), Some((id.to_string(), 12)));
        }
        assert_eq!(parse_handle("h:at..list"), None);
        assert_eq!(parse_handle("h:at.-1.list"), None);
    }
}
