//! `plumb init`, held to what `spec/skills.md` says it may touch.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use plumb_skills::{is_ours, mark, Library};
use tempfile::TempDir;

/// A repository holding `files`.
fn repo(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    for (path, text) in files {
        write(dir.path(), path, text);
    }
    dir
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn read(root: &Path, path: &str) -> String {
    fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Runs `plumb init` in `dir`: its exit code, and all it printed.
fn init(dir: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_plumb"))
        .arg("init")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let text = [out.stdout, out.stderr].concat();
    (out.status.code().unwrap(), String::from_utf8(text).unwrap())
}

#[track_caller]
fn passes(dir: &Path, args: &[&str]) -> String {
    let (code, text) = init(dir, args);
    assert_eq!(code, 0, "{text}");
    text
}

/// Every file in the repository and what it holds.
fn all(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                found.insert(path.clone(), fs::read(path).unwrap());
            }
        }
    }
    found
}

fn block() -> &'static str {
    &Library::shipped().block
}

const SKILL: &str = ".agents/skills/plumb-run-tests/SKILL.md";
const POINTER: &str = "<!-- plumb:begin -->\n@AGENTS.md\n<!-- plumb:end -->\n";

#[test]
fn an_empty_repository_gets_the_block_and_the_skills() {
    let repo = repo(&[]);
    let said = passes(repo.path(), &[]);
    assert_eq!(read(repo.path(), "AGENTS.md"), block());
    for skill in &Library::shipped().skills {
        let path = format!(".agents/skills/{}/SKILL.md", skill.name);
        assert_eq!(read(repo.path(), &path), skill.file);
        assert!(said.contains(&path), "{said}");
    }
    assert!(!repo.path().join(".claude").exists());
    assert!(!repo.path().join("CLAUDE.md").exists());
}

#[test]
fn claude_code_gets_its_own_where_it_is_used_or_asked_for() {
    for (files, args) in [
        (&[(".claude/settings.json", "{}")][..], &[][..]),
        (&[], &["--agents", "agents,claude"]),
    ] {
        let repo = repo(files);
        passes(repo.path(), args);
        assert!(repo.path().join(SKILL).exists());
        for skill in &Library::shipped().skills {
            let path = format!(".claude/skills/{}/SKILL.md", skill.name);
            assert_eq!(read(repo.path(), &path), skill.file);
        }
        for subagent in &Library::shipped().subagents {
            let path = format!(".claude/agents/{}.md", subagent.name);
            assert_eq!(read(repo.path(), &path), subagent.claude);
        }
        assert!(!repo.path().join("CLAUDE.md").exists(), "never created");
    }
}

#[test]
fn a_choice_not_made_is_not_touched() {
    let repo = repo(&[]);
    passes(repo.path(), &["--agents", "claude"]);
    assert!(!repo.path().join(".agents").exists());
    let old = mark("---\nname: plumb-run-tests\n---\n\nold\n");
    write(repo.path(), SKILL, &old);
    passes(repo.path(), &["--agents", "claude"]);
    assert_eq!(read(repo.path(), SKILL), old);
    let (code, _) = init(repo.path(), &["--agents", "cursor"]);
    assert_eq!(code, 2);
}

#[test]
fn running_it_again_changes_nothing() {
    let repo = repo(&[
        ("AGENTS.md", "# Mine\n\nRules."),
        ("CLAUDE.md", "# Mine\n"),
        (".claude/settings.json", "{}"),
    ]);
    passes(repo.path(), &[]);
    let first = all(repo.path());
    let said = passes(repo.path(), &[]);
    assert_eq!(all(repo.path()), first);
    assert!(said.contains("nothing to change"), "{said}");
    let (code, _) = init(repo.path(), &["--check"]);
    assert_eq!(code, 0);
}

#[test]
fn what_is_outside_the_block_stays_byte_for_byte() {
    // Not UTF-8, with a tab, trailing spaces and no last newline.
    let before = b"# Mine \xff\n\n\tKeep  \n\n".to_vec();
    let after = b"\n\n## After\r\nmixed\nno newline".to_vec();
    let old = b"<!-- plumb:begin -->\nold\nlines\n<!-- plumb:end -->\n".to_vec();
    let repo = repo(&[]);
    let path = repo.path().join("AGENTS.md");
    fs::write(&path, [&before[..], &old, &after].concat()).unwrap();
    passes(repo.path(), &[]);
    let expected = [&before[..], block().as_bytes(), &after].concat();
    assert_eq!(fs::read(&path).unwrap(), expected);
}

#[test]
fn a_block_is_added_at_the_end_with_a_line_between() {
    for (mine, between) in [("# Mine\n", "\n"), ("# Mine", "\n\n"), ("# Mine\n\n", "")] {
        let repo = repo(&[("AGENTS.md", mine)]);
        passes(repo.path(), &[]);
        assert_eq!(
            read(repo.path(), "AGENTS.md"),
            format!("{mine}{between}{}", block())
        );
    }
}

#[test]
fn a_file_with_crlf_gets_a_block_with_crlf() {
    let repo = repo(&[("AGENTS.md", "# Mine\r\n")]);
    passes(repo.path(), &[]);
    let text = read(repo.path(), "AGENTS.md");
    assert_eq!(
        text,
        format!("# Mine\r\n\r\n{}", block().replace('\n', "\r\n"))
    );
    passes(repo.path(), &["--check"]);
}

#[test]
fn a_block_that_ends_the_file_with_no_newline_keeps_it_so() {
    let repo = repo(&[("AGENTS.md", "<!-- plumb:begin -->\nold\n<!-- plumb:end -->")]);
    passes(repo.path(), &[]);
    assert_eq!(read(repo.path(), "AGENTS.md"), block().trim_end());
}

#[test]
fn claude_md_points_at_agents_md_unless_it_does_already() {
    for (mine, expected) in [
        ("# Mine\n", format!("# Mine\n\n{POINTER}")),
        ("See it.\n@AGENTS.md\n", "See it.\n@AGENTS.md\n".into()),
    ] {
        let repo = repo(&[("CLAUDE.md", mine)]);
        passes(repo.path(), &["--agents", "claude"]);
        assert_eq!(read(repo.path(), "CLAUDE.md"), expected);
        passes(repo.path(), &["--agents", "claude", "--check"]);
    }
}

#[test]
fn markers_that_do_not_pair_are_an_error_and_nothing_is_written() {
    const BEGIN: &str = "<!-- plumb:begin -->\n";
    const END: &str = "<!-- plumb:end -->\n";
    for text in [
        BEGIN.to_string(),
        END.to_string(),
        format!("{END}{BEGIN}"),
        format!("{BEGIN}{END}{BEGIN}{END}"),
        format!("{BEGIN}{BEGIN}{END}"),
    ] {
        for file in ["AGENTS.md", "CLAUDE.md"] {
            let repo = repo(&[(file, &text)]);
            let before = all(repo.path());
            for args in [
                &["--agents", "claude"][..],
                &["--agents", "claude", "--check"],
            ] {
                let (code, said) = init(repo.path(), args);
                assert_eq!(code, 2, "{text}: {said}");
                assert!(said.contains(file), "{said}");
                assert_eq!(all(repo.path()), before, "{text}");
            }
        }
    }
}

/// A file a person changed or wrote is kept, and that is no error.
#[test]
fn a_persons_file_is_kept_and_named() {
    let shipped = &Library::shipped().skills[0];
    let edited = shipped.file.replace("\n# ", "\n# My ");
    assert_ne!(edited, shipped.file);
    for mine in [edited.as_str(), "---\nname: plumb-run-tests\n---\nMine.\n"] {
        let path = format!(".agents/skills/{}/SKILL.md", shipped.name);
        let repo = repo(&[(&path, mine)]);
        let said = passes(repo.path(), &[]);
        assert_eq!(read(repo.path(), &path), mine);
        assert!(said.contains(&format!("kept {path}")), "{said}");
        assert_eq!(read(repo.path(), "AGENTS.md"), block(), "the rest goes on");
        passes(repo.path(), &["--check"]);
        fs::remove_file(repo.path().join(&path)).unwrap();
        passes(repo.path(), &[]);
        assert_eq!(read(repo.path(), &path), shipped.file);
    }
}

#[test]
fn an_upgrade_rewrites_plumbs_files_and_removes_those_no_longer_shipped() {
    let old = |name: &str| mark(&format!("---\nname: {name}\n---\n\nold\n"));
    let edited = old("plumb-mine").replace("old", "mine");
    let repo = repo(&[
        (SKILL, &old("plumb-run-tests")),
        (".agents/skills/plumb-gone/SKILL.md", &old("plumb-gone")),
        (".agents/skills/plumb-notes/SKILL.md", &old("plumb-notes")),
        (".agents/skills/plumb-notes/notes.md", "my notes"),
        (".agents/skills/plumb-mine/SKILL.md", &edited),
        (".agents/skills/other/SKILL.md", &old("other")),
        (".claude/agents/plumb-gone.md", &old("plumb-gone")),
        (".claude/agents/reviewer.md", "---\nname: reviewer\n---\n"),
    ]);
    let (code, said) = init(repo.path(), &["--check"]);
    assert_eq!(code, 1, "{said}");
    assert!(
        said.contains("would remove .agents/skills/plumb-gone/SKILL.md"),
        "{said}"
    );
    assert!(repo.path().join(".agents/skills/plumb-gone").exists());

    passes(repo.path(), &[]);
    let there = |path: &str| repo.path().join(path).exists();
    assert!(is_ours(&read(repo.path(), SKILL)));
    assert!(!read(repo.path(), SKILL).contains("old"));
    assert!(!there(".agents/skills/plumb-gone"));
    assert!(!there(".agents/skills/plumb-notes/SKILL.md"));
    assert!(there(".agents/skills/plumb-notes/notes.md"));
    assert!(there(".agents/skills/plumb-mine/SKILL.md"));
    assert!(there(".agents/skills/other/SKILL.md"), "not Plumb's name");
    assert!(!there(".claude/agents/plumb-gone.md"));
    assert!(there(".claude/agents/reviewer.md"));
}

#[test]
fn check_writes_nothing_and_says_what_would_change() {
    let repo = repo(&[("AGENTS.md", "# Mine\n")]);
    let before = all(repo.path());
    let (code, said) = init(repo.path(), &["--check"]);
    assert_eq!(code, 1);
    assert_eq!(all(repo.path()), before);
    assert!(said.contains("would change AGENTS.md"), "{said}");
    assert!(said.contains(&format!("would write {SKILL}")), "{said}");
}

#[test]
fn it_writes_at_the_root_from_anywhere_inside() {
    let repo = repo(&[("src/deep/a.txt", "a")]);
    passes(&repo.path().join("src/deep"), &[]);
    assert!(repo.path().join("AGENTS.md").exists());
    assert!(!repo.path().join("src/deep/AGENTS.md").exists());
}

#[cfg(unix)]
mod links {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn one_file_under_two_names_gets_one_block_and_no_pointer() {
        for (file, link) in [("AGENTS.md", "CLAUDE.md"), ("CLAUDE.md", "AGENTS.md")] {
            let repo = repo(&[(file, "# Mine\n")]);
            symlink(file, repo.path().join(link)).unwrap();
            passes(repo.path(), &["--agents", "claude"]);
            assert_eq!(read(repo.path(), file), format!("# Mine\n\n{}", block()));
            assert!(repo.path().join(link).is_symlink());
            passes(repo.path(), &["--agents", "claude", "--check"]);
        }
    }

    #[test]
    fn one_skills_folder_under_two_names_is_written_once() {
        let repo = repo(&[(".agents/skills/mine/SKILL.md", "mine")]);
        fs::create_dir(repo.path().join(".claude")).unwrap();
        symlink("../.agents/skills", repo.path().join(".claude/skills")).unwrap();
        let said = passes(repo.path(), &[]);
        assert_eq!(
            said.matches("plumb-run-tests/SKILL.md").count(),
            1,
            "{said}"
        );
        assert!(repo.path().join(SKILL).exists());
        passes(repo.path(), &["--check"]);
    }

    #[test]
    fn a_link_out_of_the_repository_is_an_error_and_nothing_is_written() {
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "shared.md", "# Shared\n");
        for (link, target) in [
            ("AGENTS.md", "shared.md"),
            ("AGENTS.md", "not-there.md"),
            (".agents", ""),
        ] {
            let repo = repo(&[]);
            symlink(outside.path().join(target), repo.path().join(link)).unwrap();
            let before = all(outside.path());
            let (code, said) = init(repo.path(), &[]);
            assert_eq!(code, 2, "{said}");
            assert!(said.contains(link), "{said}");
            assert_eq!(all(outside.path()), before);
            assert!(!repo.path().join(SKILL).exists());
        }
    }
}
