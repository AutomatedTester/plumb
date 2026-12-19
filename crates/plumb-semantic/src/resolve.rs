//! Locator resolution. Ambiguity is an error, never a coin toss.

use plumb_protocol::{
    protocol::{Candidate, Locator, Node},
    tool::{ToolError, ToolResult},
};

/// What resolving a locator against a tree produced.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolution {
    /// Exactly one node matched.
    One(String),
    /// Nothing matched.
    None,
    /// More than one matched. Each candidate carries the shortest locator
    /// that would pick it alone.
    Ambiguous(Vec<Candidate>),
}

/// Resolves a locator against a tree.
///
/// A node matches when its role is the locator's role and, if the locator
/// names one, its accessible name equals the locator's name once runs of
/// whitespace are collapsed and the ends trimmed. `within` matches any
/// ancestor, not only the parent. A handle matches the node with that id.
pub fn resolve(tree: &Node, locator: &Locator) -> ToolResult<Resolution> {
    check(locator)?;
    let mut found = Vec::new();
    collect(tree, &mut Vec::new(), locator, &mut found);
    Ok(match found.len() {
        0 => Resolution::None,
        1 => Resolution::One(found[0].0.id.clone()),
        _ => Resolution::Ambiguous(
            found
                .iter()
                .map(|(node, ancestors)| Candidate {
                    node: node.id.clone(),
                    locator: separating(tree, node, ancestors),
                })
                .collect(),
        ),
    })
}

/// A locator names a role or a handle, never both, and a name needs a role.
fn check(locator: &Locator) -> ToolResult<()> {
    match (&locator.role, &locator.handle) {
        (Some(_), Some(_)) => return Err(invalid("a locator takes a role or a handle, not both")),
        (None, None) => return Err(invalid("a locator needs a role or a handle")),
        (None, Some(_)) if locator.name.is_some() => return Err(invalid("a name needs a role")),
        _ => {}
    }
    if locator.role.as_deref() == Some("") {
        return Err(invalid("a role cannot be empty"));
    }
    if let Some(w) = &locator.within {
        check(w)?;
    }
    Ok(())
}

fn invalid(why: &str) -> ToolError {
    ToolError::Internal(format!("invalid locator: {why}"))
}

/// Collects every match with its ancestors, root first, in document order.
fn collect<'a>(
    node: &'a Node,
    ancestors: &mut Vec<&'a Node>,
    locator: &Locator,
    out: &mut Vec<(&'a Node, Vec<&'a Node>)>,
) {
    if matches(node, ancestors, locator) {
        out.push((node, ancestors.clone()));
    }
    ancestors.push(node);
    for c in &node.children {
        collect(c, ancestors, locator, out);
    }
    ancestors.pop();
}

fn matches(node: &Node, ancestors: &[&Node], locator: &Locator) -> bool {
    if !matches_self(node, locator) {
        return false;
    }
    match &locator.within {
        None => true,
        Some(w) => (0..ancestors.len()).any(|i| matches(ancestors[i], &ancestors[..i], w)),
    }
}

fn matches_self(node: &Node, locator: &Locator) -> bool {
    if let Some(h) = &locator.handle {
        return node.id == *h;
    }
    locator.role.as_deref() == Some(node.role.as_str())
        && locator
            .name
            .as_deref()
            .map_or(true, |n| normalize(n) == normalize(&node.name))
}

pub(crate) fn normalize(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn describe(node: &Node) -> Locator {
    Locator {
        role: Some(node.role.clone()),
        name: Some(normalize(&node.name)),
        ..Locator::default()
    }
}

fn picks_one(tree: &Node, locator: &Locator) -> bool {
    /// Counts matches, stopping at two.
    fn count<'a>(node: &'a Node, ancestors: &mut Vec<&'a Node>, locator: &Locator, n: &mut u8) {
        if *n >= 2 {
            return;
        }
        if matches(node, ancestors, locator) {
            *n += 1;
        }
        ancestors.push(node);
        for c in &node.children {
            count(c, ancestors, locator, n);
        }
        ancestors.pop();
    }
    let mut n = 0;
    count(tree, &mut Vec::new(), locator, &mut n);
    n == 1
}

/// The shortest locator that picks `node` alone: its own role and name, then
/// with one ancestor (nearest first), then with two, then its handle.
fn separating(tree: &Node, node: &Node, ancestors: &[&Node]) -> Locator {
    let own = describe(node);
    if picks_one(tree, &own) {
        return own;
    }
    let nearest_first: Vec<&Node> = ancestors.iter().rev().copied().collect();
    for (i, inner) in nearest_first.iter().enumerate() {
        let mut loc = own.clone();
        loc.within = Some(Box::new(describe(inner)));
        if picks_one(tree, &loc) {
            return loc;
        }
        for outer in &nearest_first[i + 1..] {
            let mut within = describe(inner);
            within.within = Some(Box::new(describe(outer)));
            let mut loc = own.clone();
            loc.within = Some(Box::new(within));
            if picks_one(tree, &loc) {
                return loc;
            }
        }
    }
    Locator {
        handle: Some(node.id.clone()),
        ..Locator::default()
    }
}
