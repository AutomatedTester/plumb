//! The mark that tells a file Plumb wrote, and nobody has changed since,
//! from a person's (`spec/skills.md`, "Skill files and prompts").

use sha2::{Digest, Sha256};

/// How the mark's line starts; the hash follows.
pub const MARK: &str = "# plumb:generated sha256:";

/// `text`, which opens with front matter, with its mark as the front
/// matter's first line.
pub fn add(text: &str) -> String {
    let rest = text
        .strip_prefix("---\n")
        .expect("a generated file opens with front matter");
    format!("---\n{MARK}{}\n{rest}", hash(text))
}

/// Whether `text` is as Plumb wrote it. Line endings may have changed: git
/// does that to a checkout.
pub fn is_ours(text: &str) -> bool {
    let text = text.replace("\r\n", "\n");
    let Some((marked, rest)) = text
        .strip_prefix("---\n")
        .and_then(|front| front.split_once('\n'))
    else {
        return false;
    };
    marked
        .strip_prefix(MARK)
        .is_some_and(|told| told == hash(&format!("---\n{rest}")))
}

fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
