//! How a source is written out for each target, and what is refused
//! (`spec/skills.md`).

use plumb_skills::{is_ours, Library, Protocol, Sources};

/// One skill, `plumb-x`, with `body`, and what else is given.
fn read(body: &str, subagents: &[(&str, &str)]) -> Result<Library, Vec<String>> {
    let skill = format!("---\nname: plumb-x\ndescription: Does x: when \"x\".\n---\n{body}\n");
    read_all(&[("skills/plumb-x/SKILL.md", &skill)], subagents, "Rules.")
}

fn read_all(
    skills: &[(&str, &str)],
    subagents: &[(&str, &str)],
    block: &str,
) -> Result<Library, Vec<String>> {
    let sources = Sources {
        skills,
        subagents,
        block: ("skills/agents-block.md", block),
    };
    Library::read(&sources, &Protocol::current())
        .map_err(|problems| problems.iter().map(|p| p.to_string()).collect())
}

/// What `body` reads as for a shell and for MCP.
#[track_caller]
fn both(body: &str) -> (String, String) {
    let library = read(body, &[]).unwrap_or_else(|p| panic!("{p:#?}"));
    let skill = &library.skills[0];
    let file = skill.file.split_once("\n---\n\n").unwrap().1;
    (file.trim_end().into(), skill.prompt.trim_end().into())
}

#[track_caller]
fn refused(body: &str, why: &str) {
    match read(body, &[]) {
        Ok(library) => panic!("{body:?} was taken: {}", library.skills[0].file),
        Err(problems) => assert!(
            problems.iter().any(|p| p.contains(why)),
            "{body:?}: {problems:#?}"
        ),
    }
}

#[test]
fn each_reference_reads_as_the_contract_says() {
    let same = |text: &str| (text.to_string(), text.to_string());
    let two = |cli: &str, mcp: &str| (cli.to_string(), mcp.to_string());
    assert_eq!(
        both("{{tool session.fork}}"),
        two("plumb session fork", "session_fork")
    );
    assert_eq!(both("{{param session.fork seq}}"), two("--seq", "seq"));
    assert_eq!(
        both("{{param tree.get max_bytes}}"),
        two("--max-bytes", "max_bytes")
    );
    assert_eq!(
        both("{{param act.perform locator.role}}"),
        same("locator.role")
    );
    assert_eq!(
        both(r#"`{{call session.fork {"run": "r-1", "seq": "<seq>"}}}`."#),
        two(
            "`plumb session fork --run r-1 --seq <seq> --json`.",
            r#"`session_fork {"run":"r-1","seq":<seq>}`."#
        )
    );
    assert_eq!(
        both("{{call session.new}}"),
        two("plumb session new --json", "session_new {}")
    );
    assert_eq!(
        both("{{field timeline.diverge first.causes}}"),
        same("first.causes")
    );
    assert_eq!(both("{{field Error data.next}}"), same("data.next"));
    assert_eq!(both("{{value Capability fork}}"), same("fork"));
    assert_eq!(
        both("{{value test.run selection affected}}"),
        same("affected")
    );
    assert_eq!(
        both("{{value timeline.diverge outcome diverged}}"),
        same("diverged")
    );
    assert_eq!(both("{{command tapes check}}"), same("plumb tapes check"));
    assert_eq!(both("{{skill plumb-x}}"), same("plumb-x"));
    assert_eq!(both("`{{literal name}}`"), same("`name`"));
}

#[test]
fn a_call_is_read_as_json_and_quoted_for_a_shell() {
    let (cli, mcp) = both(
        "{{call act.perform {\"session\": \"<session>\", \"intent\": \"type\",\n  \"text\": \"it's }} here\", \"locator\": {\"role\": \"textbox\", \"name\": \"Email\"}}\n}} then",
    );
    assert_eq!(
        cli,
        "plumb act perform --intent type --locator '{\"name\":\"Email\",\"role\":\"textbox\"}' \
         --session <session> --text 'it'\\''s }} here' --json then"
    );
    assert!(
        mcp.starts_with("act_perform {\"intent\":\"type\","),
        "{mcp}"
    );
    assert!(mcp.ends_with("\"text\":\"it's }} here\"} then"), "{mcp}");
}

#[test]
fn a_reference_may_break_across_lines_in_a_code_span() {
    let (cli, _) = both(
        "`{{call session.fork\n{\"run\": \"r-1\", \"seq\": 1}}}` and `{{param\nsession.fork seq}}`",
    );
    assert_eq!(
        cli,
        "`plumb session fork --run r-1 --seq 1 --json` and `--seq`"
    );
    let (cli, _) = both("{{ tool session.fork }} {{ call\nsession.new }}");
    assert_eq!(cli, "plumb session fork plumb session new --json");
}

#[test]
fn a_nested_call_may_end_in_braces() {
    let (_, mcp) = both(
        r#"{{call act.perform {"session": "s", "intent": "tap", "locator": {"role": "button"}}}} x"#,
    );
    assert_eq!(
        mcp,
        r#"act_perform {"intent":"tap","locator":{"role":"button"},"session":"s"} x"#
    );
}

/// Git may check the sources out with CRLF.
#[test]
fn sources_read_the_same_with_crlf() {
    let text = "---\nname: plumb-x\ndescription: x\n---\na\n\nb\n";
    let path = "skills/plumb-x/SKILL.md";
    let lf = read_all(&[(path, text)], &[], "a\nb\n").unwrap();
    let crlf = text.replace('\n', "\r\n");
    let crlf = read_all(&[(path, &crlf)], &[], "a\r\nb\r\n").unwrap();
    assert_eq!(crlf.skills[0].file, lf.skills[0].file);
    assert_eq!(crlf.block, lf.block);
}

#[test]
fn a_reference_that_is_wrong_is_reported_once() {
    let problems = read(r#"{{call clock.advance {"session": "<s>"}}} x"#, &[])
        .err()
        .unwrap();
    assert_eq!(problems.len(), 1, "{problems:#?}");
}

#[test]
fn a_reference_to_what_is_not_there_is_refused_with_what_is() {
    refused("{{tool session.start}}", "no method session.start");
    refused(
        "{{param session.fork sek}}",
        "session.fork's params has no sek there; it has capabilities, run, seq",
    );
    refused("{{field test.run nope}}", "test.run has no nope there");
    refused("{{field Nope x}}", "no method Nope");
    refused("{{value Capability fly}}", "Capability is never \"fly\"");
    refused(
        "{{value test.run selection some}}",
        "test.run's selection is never \"some\"; it is affected, all",
    );
    refused("{{skill plumb-y}}", "no skill named plumb-y");
    refused("{{command test run}}", "is a method: use {{tool test.run}}");
    refused("{{verb x}}", "{{verb x}} is no reference");
    refused("{{tool session.fork", "{{ with no }} after it");
}

#[test]
fn a_call_the_daemon_would_refuse_is_refused() {
    refused(
        r#"{{call session.fork {"run": "r-1"}}}"#,
        "would refuse this",
    );
    refused(
        r#"{{call session.fork {"run": "r-1", "seq": "one"}}}"#,
        "would refuse this",
    );
    refused(
        r#"{{call session.fork {"run": "r-1", "sek": 1}}}"#,
        "has no sek there",
    );
    refused(r#"{{call session.fork {"run": }}}"#, "not JSON");
    // A placeholder is one word, or it would be two for a shell.
    refused(
        r#"{{call session.fork {"run": "r", "seq": "<the seq>"}}}"#,
        "would refuse this",
    );
    refused(r#"{{call session.new {} now}}"#, "one JSON object and }}");
}

#[test]
fn a_name_written_out_is_refused_wherever_it_stands() {
    for (body, reference) in [
        ("Call session.fork.", "{{tool session.fork}}"),
        ("Call `session_fork` now.", "{{tool session.fork}}"),
        (
            "Run `plumb session fork --run {{literal r}}`.",
            "{{tool session.fork}}",
        ),
        ("```sh\nplumb session fork\n```", "{{tool session.fork}}"),
        ("```\nsession_fork\n```", "{{tool session.fork}}"),
        ("Pass `max_bytes`.", " max_bytes}}"),
        ("Pass `--max-bytes`.", " max_bytes}}"),
        ("Needs `pass_through`.", "{{value Capability pass_through}}"),
        ("Needs ``fork``.", "{{value Capability fork}}"),
        ("Run `plumb tapes check`.", "{{command ...}}"),
        ("Run `X=1 plumb --version`.", "{{command ...}}"),
        ("~~~bash\nplumb up\n~~~", "{{command ...}}"),
        ("Run `$(plumb tapes check)`.", "{{command ...}}"),
        ("Call `mcp__plumb__session_fork`.", "{{tool session.fork}}"),
        ("Then plumb session\nfork it.", "{{tool session.fork}}"),
        ("Then plumb  session fork.", "{{tool session.fork}}"),
        (
            "```sh\nplumb \\\n  session fork\n```",
            "{{tool session.fork}}",
        ),
        (
            "```text x``` is inline\n`fork`",
            "{{value Capability fork}}",
        ),
    ] {
        refused(body, reference);
    }
}

#[test]
fn a_problem_says_the_line_it_is_on() {
    let body = "\n{{only mcp}}\nfine\n{{end}}\n{{call test.run\n{\"selection\": \"all\"}}}\n`fork`";
    let problems = read(body, &[]).err().unwrap();
    // Front matter is four lines; the body's first is the fifth.
    assert_eq!(problems.len(), 1, "{problems:#?}");
    assert!(
        problems[0].starts_with("skills/plumb-x/SKILL.md:11: `fork` is written out"),
        "{problems:#?}"
    );
}

#[test]
fn what_only_looks_like_a_name_is_left_alone() {
    let body = "Plumb runs it, with plumb's own `plumb.toml` and plumb-x.\n\
                See test.run.ts. Ask plumb.\n\nsession fork\n\
                A fork may record a run; `my_session_fork` and `x/session.fork` are not Plumb's.\n\
                ```ts\nawait session.end(); // plumb up\n```\n\
                ```python\nseq = 1\n```";
    let (cli, mcp) = both(body);
    assert_eq!(cli, body);
    assert_eq!(mcp, body);
}

#[test]
fn a_part_for_one_target_is_left_out_of_the_other() {
    let (cli, mcp) = both(
        "a\n{{only cli}}\nshell `{{tool tree.get}}`\n{{end}}\n{{only mcp}}\ntools\n{{end}}\nb",
    );
    assert_eq!(cli, "a\nshell `plumb tree get`\nb");
    assert_eq!(mcp, "a\ntools\nb");
    refused("{{only cli}}\na", "no {{end}} after it");
    refused("{{end}}", "no {{only}} before it");
    refused("{{only cli}}\n{{only mcp}}\na\n{{end}}", "inside another");
    // What only one target gets is still checked.
    refused("{{only mcp}}\n`fork`\n{{end}}", "`fork` is written out");
    refused("{{only cli}}\n`fork`\n{{end}}", "`fork` is written out");
}

#[test]
fn a_skill_file_opens_with_its_mark_and_quoted_front_matter() {
    let library = read("Do x.", &[]).unwrap();
    let file = &library.skills[0].file;
    let lines: Vec<&str> = file.lines().collect();
    assert_eq!(lines[0], "---");
    assert!(lines[1].starts_with("# plumb:generated sha256:"));
    assert_eq!(
        lines[2..],
        [
            "name: plumb-x",
            "description: \"Does x: when \\\"x\\\".\"",
            "license: Apache-2.0",
            "---",
            "",
            "Do x."
        ]
    );
    assert!(is_ours(file));
    assert!(is_ours(&file.replace('\n', "\r\n")), "git may change these");
    assert!(!is_ours(&file.replace("Do x.", "Do y.")), "a person's edit");
    assert!(!is_ours(&file.replacen(lines[1], "# mine", 1)));
    assert!(!is_ours("Do x."));
}

#[test]
fn a_skill_is_named_after_its_folder_and_is_short() {
    let skill = |name: &str, body: &str| {
        let text = format!("---\nname: {name}\ndescription: x\n---\n{body}");
        read_all(&[("skills/plumb-x/SKILL.md", &text)], &[], "Rules.")
            .err()
            .unwrap_or_default()
            .join("\n")
    };
    assert_eq!(skill("plumb-x", "fine"), "");
    assert!(skill("plumb-y", "x").contains("not its folder's"));
    assert!(skill("x", "x").contains("is no SkillHeader"));
    assert!(skill("plumb-x\nmodel: big", "x").contains("not \"model: big\""));
    assert!(skill("plumb-x", &"a\n".repeat(150)).contains("at most 150"));
    let no_front = read_all(&[("skills/plumb-x/SKILL.md", "x")], &[], "Rules.");
    assert!(no_front.err().unwrap()[0].contains("needs front matter"));
}

#[test]
fn a_description_takes_no_references_and_no_names() {
    for (description, why) in [
        ("Uses {{tool tree.get}}.", "takes no references"),
        ("Uses tree.get.", "is written out"),
    ] {
        let text = format!("---\nname: plumb-x\ndescription: {description}\n---\nx");
        let problems = read_all(&[("skills/plumb-x/SKILL.md", &text)], &[], "Rules.")
            .err()
            .unwrap();
        assert!(problems[0].contains(why), "{problems:#?}");
        assert!(problems[0].contains("SKILL.md:3: "), "{problems:#?}");
    }
}

#[test]
fn the_block_is_short_and_between_its_markers() {
    let library = read_all(&[], &[], "\nRun `{{tool test.run}}`.\n\n").unwrap();
    assert_eq!(
        library.block,
        "<!-- plumb:begin -->\nRun `plumb test run`.\n<!-- plumb:end -->\n"
    );
    let long = read_all(&[], &[], &"a\n".repeat(39)).err().unwrap();
    assert!(
        long[0].contains("41 lines written out; at most 40"),
        "{long:?}"
    );
    let marked = read_all(&[], &[], "<!-- plumb:end -->").err().unwrap();
    assert!(marked[0].contains("markers are added"), "{marked:?}");
}

const REFRESHER: &str = r#"name = "plumb-refresher"
description = "Records."
skills = ["plumb-x"]
methods = ["test.run", "handle.read"]
capabilities = ["record", "pass_through"]
started_by = "person"
record_tapes = true
prompt = """
Record with `{{tool test.run}}`.
"""
"#;

#[test]
fn a_subagent_has_its_own_capped_server_and_only_its_tools() {
    let library = read(
        "Use `{{tool test.run}}`.",
        &[("skills/subagents/plumb-refresher.toml", REFRESHER)],
    )
    .unwrap();
    let file = &library.subagents[0].claude;
    assert!(is_ours(file));
    let (_, rest) = file.split_once("\nname: ").unwrap();
    assert_eq!(
        rest,
        r#"plumb-refresher
description: "Records. Never start it unless a person asked for it."
tools: Read, Grep, Glob, mcp__plumb-refresher__test_run, mcp__plumb-refresher__handle_read
mcpServers:
  - plumb-refresher:
      type: stdio
      command: plumb
      args: ["mcp","--capabilities","record,pass_through","--record-tapes"]
---

Record with `test_run`.

These skills say how. A tool they name that you do not have is not yours to
use: say what you could not do.

<skill name="plumb-x">

Use `test_run`.

</skill>
"#
    );
}

#[test]
fn a_subagent_with_no_capabilities_is_capped_at_none() {
    let source = REFRESHER
        .replace(r#"["record", "pass_through"]"#, "[]")
        .replace("record_tapes = true\n", "");
    let library = read("x", &[("skills/subagents/plumb-refresher.toml", &source)]).unwrap();
    assert!(library.subagents[0]
        .claude
        .contains(r#"args: ["mcp","--capabilities","none"]"#));
}

#[test]
fn a_subagent_that_does_not_hold_together_is_refused() {
    for (from, to, why) in [
        ("\"plumb-x\"", "\"plumb-y\"", "no skill named \"plumb-y\""),
        (
            "\"test.run\", ",
            "",
            "uses test.run, which is not in methods",
        ),
        ("\"test.run\"", "\"test.start\"", "is no Subagent"),
        ("\"record\", ", "", "is no Subagent"),
        ("plumb-refresher", "plumb-other", "not its file's"),
        ("name = ", "name ", "is not TOML"),
        (
            "`{{tool test.run}}`",
            "test_run",
            ":9: test_run is written out",
        ),
    ] {
        let source = REFRESHER.replace(from, to);
        let problems = read("x", &[("skills/subagents/plumb-refresher.toml", &source)])
            .err()
            .unwrap();
        assert!(problems.iter().any(|p| p.contains(why)), "{problems:#?}");
    }
}

#[test]
fn a_prompts_problem_says_its_line_however_the_prompt_is_quoted() {
    for (prompt, line) in [
        ("prompt = \"\"\"\nfine\ntest_run\"\"\"", 10),
        ("prompt='\'\'\nfine\ntest_run\n'\'\'", 10),
        ("prompt = \"test_run\"", 8),
    ] {
        let (head, _) = REFRESHER.split_once("prompt = ").unwrap();
        let source = format!("{head}{prompt}\n");
        let problems = read("x", &[("skills/subagents/plumb-refresher.toml", &source)])
            .err()
            .unwrap();
        assert!(
            problems[0].contains(&format!(".toml:{line}: test_run")),
            "{problems:#?}"
        );
    }
}
