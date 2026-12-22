//! The commands Plumb's skills tell an agent to run (`skills/`), held to
//! the ones this CLI has. The protocol's names in them are checked by
//! `crates/plumb-skills`, which cannot see the CLI.

use clap::{error::ErrorKind, CommandFactory};
use plumb_protocol::protocol::Method;
use plumb_skills::Library;
use serde_json::{json, Value};

use crate::{methods, Cli};

/// Why the CLI would not take `words` after `plumb`, if it would not. A
/// skill may leave out what the command needs, or stand `<word>` for a
/// value.
fn refusal(words: &[String]) -> Option<String> {
    let line = std::iter::once("plumb").chain(words.iter().map(String::as_str));
    let error = Cli::command().try_get_matches_from(line).err()?;
    let placeholder = || words.iter().any(|w| w.starts_with('<'));
    match error.kind() {
        ErrorKind::DisplayHelp
        | ErrorKind::DisplayVersion
        | ErrorKind::MissingRequiredArgument
        | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => None,
        ErrorKind::ValueValidation if placeholder() => None,
        _ => Some(error.to_string()),
    }
}

#[test]
fn every_command_the_skills_name_is_one_of_plumbs() {
    let wrong: Vec<String> = Library::shipped()
        .commands
        .iter()
        .filter_map(|used| {
            let why = refusal(&used.words)?;
            Some(format!("{}:{}: {why}", used.path, used.line))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_command_or_option_the_skills_cannot_name_is_told_apart() {
    let refused = |line: &str| {
        let words: Vec<String> = line.split(' ').map(String::from).collect();
        refusal(&words).is_some()
    };
    for right in [
        "tapes check",
        "gaps --unverified",
        "query",
        "query <run> --from <seq>",
        "up --record-tapes",
        "--version",
    ] {
        assert!(!refused(right), "{right}");
    }
    for wrong in [
        "tapes record",
        "gaps --all",
        "no-such",
        "query <run> --nope",
    ] {
        assert!(refused(wrong), "{wrong}");
    }
}

/// What a `{{call ...}}` reference writes for a shell, the CLI reads back
/// as the same call.
#[test]
fn a_call_written_for_a_shell_reads_back_as_the_same_call() {
    for (method, params) in [
        (Method::SessionNew, json!({})),
        (
            Method::SessionNew,
            json!({"client": "none", "capabilities": ["fork", "promote"]}),
        ),
        (Method::SessionFork, json!({"run": "r-1", "seq": 41})),
        (
            Method::ActPerform,
            json!({"session": "s", "intent": "type", "text": "it's $5 \"now\"\n",
                   "locator": {"role": "textbox", "name": "E-mail"}}),
        ),
        (
            Method::HttpSend,
            json!({"session": "s", "service": "cart", "method": "POST", "path": "/a?b=c&d",
                   "body": "text"}),
        ),
        (Method::HttpSend, json!({"body": {"a": [1, null, true]}})),
        (Method::GraphGaps, json!({"lists": ["unexercised"]})),
    ] {
        let line = plumb_skills::call(method, &params);
        let shell = std::process::Command::new("sh")
            .args(["-c", &format!("printf '%s\\0' {line}")])
            .output()
            .expect("sh runs");
        let words = String::from_utf8(shell.stdout).unwrap();
        let words: Vec<String> = words
            .trim_end_matches('\0')
            .split('\0')
            .map(String::from)
            .collect();
        assert_eq!(words[0], "plumb");
        assert_eq!(methods::method_of(&words[1..]), Some(method), "{line}");
        let read =
            methods::params_of(method, &words[3..]).unwrap_or_else(|e| panic!("{line}: {e}"));
        assert_eq!(Value::Object(read), params, "{line}");
        assert!(line.ends_with(" --json"), "{line}");
    }
}
