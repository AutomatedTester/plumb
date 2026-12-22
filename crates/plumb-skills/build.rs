//! Compiles in every source under `skills/`, so adding a skill or a
//! subagent needs no change here.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    let skills = Path::new(&env::var("CARGO_MANIFEST_DIR").expect("cargo sets it"))
        .join("../../skills")
        .canonicalize()
        .expect("skills/ is in the repository");
    println!("cargo:rerun-if-changed={}", skills.display());
    let list = |files: Vec<PathBuf>| {
        let entries: Vec<String> = files
            .iter()
            .map(|f| {
                let path = f.strip_prefix(&skills).expect("under skills/");
                // The same name on every system.
                let path = path.to_string_lossy().replace('\\', "/");
                format!("(\"skills/{path}\", include_str!({f:?}))")
            })
            .collect();
        format!("&[{}]", entries.join(", "))
    };
    let folders = entries(&skills)
        .into_iter()
        .map(|dir| dir.join("SKILL.md"))
        .filter(|file| file.is_file())
        .collect();
    let subagents = entries(&skills.join("subagents"))
        .into_iter()
        .filter(|file| file.extension().is_some_and(|e| e == "toml"))
        .collect();
    let code = format!(
        "pub const SHIPPED: Sources<'static> = Sources {{ skills: {}, subagents: {}, block: ({:?}, include_str!({:?})) }};\n",
        list(folders),
        list(subagents),
        "skills/agents-block.md",
        skills.join("agents-block.md"),
    );
    let out = PathBuf::from(env::var("OUT_DIR").expect("cargo sets it")).join("shipped.rs");
    fs::write(out, code).expect("OUT_DIR can be written");
}

/// What `dir` holds, in name order; nothing if it is not there.
fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}
