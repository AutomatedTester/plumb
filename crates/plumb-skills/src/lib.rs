//! The skills, subagents and AGENTS.md block Plumb ships for the agents of
//! a project that uses it (`spec/skills.md`).
//!
//! The sources are in `skills/` and compiled in. Each names the protocol
//! only through references such as `{{tool session.fork}}`, which are
//! checked against `spec/protocol.schema.json` and written out for an agent
//! with a shell ([`Target::Cli`]) or one with MCP tools ([`Target::Mcp`]).
//! [`Library::read`] reports everything wrong with a set of sources, and a
//! test holds the shipped ones to it.

mod mark;
mod protocol;
mod render;

use std::{collections::BTreeSet, fmt, sync::OnceLock};

use plumb_protocol::{
    protocol::Method,
    skills::{SkillHeader, StartedBy, Subagent as Source, BLOCK_MARKERS},
    validate::{self, Schema},
};
use serde_json::{json, Value};

pub use mark::{add as mark, is_ours, MARK};
pub use protocol::Protocol;
pub use render::Target;
use render::{Context, Rendered};

/// The most lines a rendered skill may have.
pub const SKILL_LINES: usize = 150;
/// The most lines the block may have, its markers included.
pub const BLOCK_LINES: usize = 40;

/// Source files, each as its path from the repository root and its text.
#[derive(Debug, Clone, Copy)]
pub struct Sources<'a> {
    pub skills: &'a [(&'a str, &'a str)],
    pub subagents: &'a [(&'a str, &'a str)],
    pub block: (&'a str, &'a str),
}

include!(concat!(env!("OUT_DIR"), "/shipped.rs"));

/// Something wrong with a source, and where.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Problem {
    pub path: String,
    pub line: usize,
    pub message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.path, self.line, self.message)
    }
}

/// A `{{command ...}}` reference: a command of the CLI that is no method.
/// Only the CLI knows its own commands, so its tests check these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandUse {
    pub path: String,
    pub line: usize,
    /// The words after `plumb`.
    pub words: Vec<String>,
}

/// One skill, written out.
#[derive(Debug, Clone)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// Its `SKILL.md`, for an agent with a shell, marked as Plumb's.
    pub file: String,
    /// Its MCP prompt's text.
    pub prompt: String,
}

/// One subagent, written out.
#[derive(Debug, Clone)]
pub struct Subagent {
    pub name: String,
    pub description: String,
    /// Its file for Claude Code, `.claude/agents/<name>.md`, marked as
    /// Plumb's.
    pub claude: String,
}

/// Everything Plumb ships for agents, written out.
#[derive(Debug, Clone)]
pub struct Library {
    pub skills: Vec<Skill>,
    pub subagents: Vec<Subagent>,
    /// The block for AGENTS.md: from its first marker to its last, each
    /// line ending in LF.
    pub block: String,
    pub commands: Vec<CommandUse>,
}

impl Library {
    /// What this build of Plumb ships.
    pub fn shipped() -> &'static Library {
        static LIBRARY: OnceLock<Library> = OnceLock::new();
        LIBRARY.get_or_init(|| {
            Library::read(&SHIPPED, &Protocol::current()).unwrap_or_else(|problems| {
                let lines: Vec<String> = problems.iter().map(Problem::to_string).collect();
                panic!(
                    "the shipped skills are checked by tests:\n{}",
                    lines.join("\n")
                )
            })
        })
    }

    /// Checks `sources` against `protocol` and writes them out, or gives
    /// everything that is wrong with them, in order.
    pub fn read(sources: &Sources, protocol: &Protocol) -> Result<Library, Vec<Problem>> {
        let mut problems = BTreeSet::new();
        let mut library = Library {
            skills: Vec::new(),
            subagents: Vec::new(),
            block: String::new(),
            commands: Vec::new(),
        };
        let names: Vec<&str> = sources
            .skills
            .iter()
            .filter_map(|(path, _)| path.rsplit('/').nth(1))
            .collect();
        let context = Context {
            protocol,
            skills: &names,
        };
        // Each skill's body for MCP, for the subagents that carry it.
        let mut bodies: Vec<(String, String)> = Vec::new();

        // Git may have checked the sources out with CRLF.
        let lf = |text: &str| text.replace("\r\n", "\n");

        for (path, text) in sources.skills {
            let text = &lf(text);
            let mut page = Page::new(path, &mut problems, &mut library.commands);
            let Some((header, body, first)) = page.front_matter(text) else {
                continue;
            };
            let folder = path.rsplit('/').nth(1).unwrap_or_default();
            if header.name != folder {
                page.problem(1, format!("name is {:?}, not its folder's", header.name));
            }
            page.valid(1, "SkillHeader", &json!(header));
            let line = line_of(text, "description");
            page.description(&context, line, &header.description);
            let cli = page.render(&context, body, first, Target::Cli).text;
            let mcp = page.render(&context, body, first, Target::Mcp).text;
            let file = mark::add(&format!(
                "---\nname: {}\ndescription: {}\nlicense: Apache-2.0\n---\n\n{}\n",
                header.name,
                yaml(&header.description),
                cli.trim(),
            ));
            page.at_most(SKILL_LINES, &file);
            let prompt = format!("{}\n", mcp.trim());
            bodies.push((header.name.clone(), prompt.clone()));
            library.skills.push(Skill {
                name: header.name,
                description: header.description,
                file,
                prompt,
            });
        }

        for (path, text) in sources.subagents {
            let text = &lf(text);
            let mut page = Page::new(path, &mut problems, &mut library.commands);
            let Some(source) = page.subagent(text) else {
                continue;
            };
            let file = path.rsplit('/').next().unwrap_or_default();
            if file != format!("{}.toml", source.name) {
                page.problem(1, format!("name is {:?}, not its file's", source.name));
            }
            let line = line_of(text, "description");
            page.description(&context, line, &source.description);
            // Lines count from the prompt's first.
            let key = line_of(text, "prompt");
            let opens = text.lines().nth(key - 1).unwrap_or_default().trim_end();
            let first = key + usize::from(opens.ends_with("\"\"\"") || opens.ends_with("'''"));
            let prompt = page.render(&context, &source.prompt, first, Target::Mcp);
            for method in &prompt.tools {
                if !source.methods.iter().any(|m| m.as_str() == method) {
                    page.problem(
                        first,
                        format!("the prompt uses {method}, which is not in methods"),
                    );
                }
            }
            let mut skills = Vec::new();
            for name in &source.skills {
                match bodies.iter().find(|(n, _)| n == name) {
                    Some(skill) => skills.push(skill),
                    None => page.problem(1, format!("no skill named {name:?}")),
                }
            }
            library.subagents.push(Subagent {
                name: source.name.clone(),
                description: source.description.clone(),
                claude: claude(&source, &prompt.text, &skills),
            });
        }

        let (path, text) = sources.block;
        let text = &lf(text);
        let mut page = Page::new(path, &mut problems, &mut library.commands);
        let body = page.render(&context, text, 1, Target::Cli).text;
        if body.lines().any(|l| BLOCK_MARKERS.contains(&l)) {
            page.problem(1, "the markers are added when it is written".into());
        }
        let [begin, end] = BLOCK_MARKERS;
        library.block = format!("{begin}\n{}\n{end}\n", body.trim());
        page.at_most(BLOCK_LINES, &library.block);

        if problems.is_empty() {
            Ok(library)
        } else {
            Err(problems.into_iter().collect())
        }
    }
}

/// The line, from 1, that `key` starts in front matter or TOML.
fn line_of(text: &str, key: &str) -> usize {
    1 + text
        .lines()
        .position(|line| {
            line.trim_start()
                .strip_prefix(key)
                .is_some_and(|rest| rest.trim_start().starts_with([':', '=']))
        })
        .unwrap_or(0)
}

/// `text` as a YAML string: JSON's are.
fn yaml(text: &str) -> String {
    Value::from(text).to_string()
}

/// A subagent's file for Claude Code. Its MCP server is its own, named
/// after it: a server it inherits under the same name has no ceiling.
fn claude(source: &Source, prompt: &str, skills: &[&(String, String)]) -> String {
    let name = &source.name;
    let mut description = source.description.clone();
    if source.started_by == StartedBy::Person {
        description.push_str(" Never start it unless a person asked for it.");
    }
    let mut tools: Vec<String> = ["Read", "Grep", "Glob"].map(String::from).to_vec();
    tools.extend(
        source
            .methods
            .iter()
            .map(|m| format!("mcp__{name}__{}", m.mcp_tool())),
    );
    let ceiling: Vec<String> = source
        .capabilities
        .iter()
        .filter_map(|c| json!(c).as_str().map(String::from))
        .collect();
    let ceiling = if ceiling.is_empty() {
        "none".to_string()
    } else {
        ceiling.join(",")
    };
    let mut args = vec!["mcp", "--capabilities", &ceiling];
    if source.record_tapes == Some(true) {
        args.push("--record-tapes");
    }
    let mut file = format!(
        "---\nname: {name}\ndescription: {}\ntools: {}\nmcpServers:\n  - {name}:\n      \
         type: stdio\n      command: plumb\n      args: {}\n---\n\n{}\n",
        yaml(&description),
        tools.join(", "),
        json!(args),
        prompt.trim(),
    );
    if !skills.is_empty() {
        file.push_str(
            "\nThese skills say how. A tool they name that you do not have is not yours to\nuse: say \
             what you could not do.\n",
        );
    }
    for (name, body) in skills {
        file.push_str(&format!("\n<skill name=\"{name}\">\n\n{body}\n</skill>\n"));
    }
    mark::add(&file)
}

/// One source being read: where its problems and commands go.
struct Page<'a> {
    path: &'a str,
    problems: &'a mut BTreeSet<Problem>,
    commands: &'a mut Vec<CommandUse>,
}

impl<'a> Page<'a> {
    fn new(
        path: &'a str,
        problems: &'a mut BTreeSet<Problem>,
        commands: &'a mut Vec<CommandUse>,
    ) -> Self {
        Page {
            path,
            problems,
            commands,
        }
    }

    fn problem(&mut self, line: usize, message: String) {
        self.problems.insert(Problem {
            path: self.path.to_string(),
            line,
            message,
        });
    }

    /// The front matter, the body and the body's first line.
    fn front_matter<'t>(&mut self, text: &'t str) -> Option<(SkillHeader, &'t str, usize)> {
        let split = text
            .strip_prefix("---\n")
            .and_then(|rest| rest.split_once("\n---\n"));
        let Some((front, body)) = split else {
            self.problem(1, "needs front matter between two --- lines".into());
            return None;
        };
        let mut header = SkillHeader {
            name: String::new(),
            description: String::new(),
        };
        for (i, line) in front.lines().enumerate() {
            match line.split_once(": ") {
                Some(("name", v)) if header.name.is_empty() => header.name = v.trim().into(),
                Some(("description", v)) if header.description.is_empty() => {
                    header.description = v.trim().into();
                }
                _ => self.problem(
                    i + 2,
                    format!("front matter is one name and one description, not {line:?}"),
                ),
            }
        }
        Some((header, body, front.lines().count() + 3))
    }

    fn subagent(&mut self, text: &str) -> Option<Source> {
        let table: toml::Table = match toml::from_str(text) {
            Ok(table) => table,
            Err(e) => {
                self.problem(1, format!("is not TOML: {}", e.message()));
                return None;
            }
        };
        let value = json!(table);
        if !self.valid(1, "Subagent", &value) {
            return None;
        }
        match serde_json::from_value(value) {
            Ok(source) => Some(source),
            Err(e) => {
                self.problem(1, e.to_string());
                None
            }
        }
    }

    fn valid(&mut self, line: usize, def: &str, value: &Value) -> bool {
        let errors = validate::errors(Schema::Skills, def, value);
        for error in &errors {
            self.problem(line, format!("is no {def}: {error}"));
        }
        errors.is_empty()
    }

    /// A description is read before anything is written out for a target,
    /// so it takes no references.
    fn description(&mut self, context: &Context, line: usize, text: &str) {
        if text.contains("{{") {
            self.problem(line, "a description takes no references".into());
            return;
        }
        self.render(context, text, line, Target::Cli);
    }

    fn render(&mut self, context: &Context, text: &str, first: usize, target: Target) -> Rendered {
        let rendered = render::render(context, text, target);
        for (line, message) in &rendered.problems {
            self.problem(line + first, message.clone());
        }
        for (line, words) in &rendered.commands {
            let used = CommandUse {
                path: self.path.to_string(),
                line: line + first,
                words: words.clone(),
            };
            if !self.commands.contains(&used) {
                self.commands.push(used);
            }
        }
        rendered
    }

    fn at_most(&mut self, most: usize, text: &str) {
        let lines = text.lines().count();
        if lines > most {
            self.problem(1, format!("is {lines} lines written out; at most {most}"));
        }
    }
}

/// The CLI command that makes a call, as [`Target::Cli`] writes it.
pub fn call(method: Method, params: &Value) -> String {
    render::cli_call(&Protocol::current(), method, params)
}
