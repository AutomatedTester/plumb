//! Corrupting one function's output in its source: what it returns comes
//! out wrong but of the same shape (a number one more, a string longer, a
//! list or object with each value wrong), and a function that returns
//! nothing does nothing.

use tree_sitter::{Node, Parser};

/// A language whose functions can be corrupted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Python,
    JavaScript,
    TypeScript,
    Tsx,
}

impl Language {
    /// The language of a source file, by its extension.
    pub fn of(path: &str) -> Option<Language> {
        let (_, extension) = path.rsplit_once('.')?;
        Some(match extension {
            "py" => Language::Python,
            "js" | "mjs" | "cjs" | "jsx" => Language::JavaScript,
            // A declaration file has no code.
            _ if path.ends_with(".d.ts") => return None,
            "ts" | "mts" | "cts" => Language::TypeScript,
            "tsx" => Language::Tsx,
            _ => return None,
        })
    }

    fn grammar(self) -> tree_sitter::Language {
        match self {
            Language::Python => tree_sitter_python::LANGUAGE.into(),
            Language::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Language::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Language::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        }
    }
}

/// A function some changed line is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// Its name, after its class's if it is a method: `Cart.total`.
    pub name: String,
    /// The line it starts on, from 1.
    pub line: usize,
    /// Whether it returns a value, so what it returns is corrupted;
    /// otherwise it is made to do nothing.
    pub returns: bool,
    /// The whole file, with only this function's output corrupted.
    pub corrupted: String,
}

/// The named functions of `source` that hold a line of `changed` (first and
/// last lines, from 1), each with its output corrupted, in the order they
/// appear. A line in a callback belongs to the named function around it;
/// blank lines and comments belong to none. `None` when `source` does not
/// parse.
pub fn functions(
    language: Language,
    source: &str,
    changed: &[(usize, usize)],
) -> Option<Vec<Function>> {
    let mut parser = Parser::new();
    parser.set_language(&language.grammar()).ok()?;
    let tree = parser.parse(source, None)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let mut all = Vec::new();
    named_in(root, source, &mut all);
    let mut found: Vec<Node> = Vec::new();
    for (i, line) in source.lines().enumerate() {
        let number = i + 1;
        let is_changed = changed.iter().any(|(a, b)| (*a..=*b).contains(&number));
        let text = line.trim_end();
        if !is_changed || text.trim().is_empty() {
            continue;
        }
        let at = tree_sitter::Point::new(i, text.len() - text.trim_start().len());
        // A line inside a comment, or a Python docstring, is no code.
        let node = root.descendant_for_point_range(at, at);
        if node.is_some_and(is_comment) {
            continue;
        }
        // The functions that start on the line, else the innermost around
        // it: those come in order, so the last that holds it.
        let starts: Vec<Node> = all
            .iter()
            .filter(|f| f.start_position().row == i)
            .copied()
            .collect();
        let around = all
            .iter()
            .rfind(|f| f.start_position() < at && at < f.end_position());
        let of_line = match starts.is_empty() {
            true => around.copied().into_iter().collect(),
            false => starts,
        };
        for f in of_line {
            if !found.contains(&f) {
                found.push(f);
            }
        }
    }
    found.sort_by_key(Node::start_byte);
    Some(
        found
            .into_iter()
            .filter_map(|f| corrupt(language, source, f))
            .collect(),
    )
}

/// Every named function under `node`, in the order they start.
fn named_in<'a>(node: Node<'a>, source: &str, out: &mut Vec<Node<'a>>) {
    if named(node, source).is_some() {
        out.push(node);
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        named_in(child, source, out);
    }
}

fn is_comment(node: Node) -> bool {
    let docstring = |n: Node| {
        n.kind() == "string"
            && n.parent()
                .is_some_and(|p| p.kind() == "expression_statement")
    };
    let mut node = Some(node);
    while let Some(n) = node {
        if n.kind() == "comment" || docstring(n) {
            return true;
        }
        node = n.parent();
    }
    false
}

fn is_function(node: Node) -> bool {
    matches!(
        node.kind(),
        // `lambda` is Python's; its body is what it returns.
        "function_definition"
            | "function_declaration"
            | "generator_function_declaration"
            | "method_definition"
            | "arrow_function"
            | "function_expression"
            | "generator_function"
            | "lambda"
    )
}

/// The name a function has: its own, or that of the variable, property or
/// class field it is the value of. `None` for any other node.
fn named<'a>(node: Node, source: &'a str) -> Option<&'a str> {
    if !is_function(node) || node.kind() == "lambda" {
        return None;
    }
    let own = node.child_by_field_name("name");
    let name = own.or_else(|| {
        let parent = node.parent()?;
        let field = match parent.kind() {
            "variable_declarator" | "public_field_definition" => "name",
            "field_definition" => "property",
            "pair" => "key",
            _ => return None,
        };
        parent.child_by_field_name(field)
    })?;
    source.get(name.byte_range())
}

/// Text to put at a place in the source, instead of what is there.
struct Edit {
    from: usize,
    to: usize,
    text: String,
}

fn corrupt(language: Language, source: &str, function: Node) -> Option<Function> {
    let name = named(function, source)?;
    // A class cannot be made without its constructor, so doing nothing is
    // not an output it could have.
    if function.kind() == "method_definition" && name == "constructor" {
        return None;
    }
    let body = function.child_by_field_name("body")?;
    let mut edits = Vec::new();
    let mut returned = Vec::new();
    if function.kind() == "arrow_function" && body.kind() != "statement_block" {
        returned.push(body);
    } else {
        returns(body, &mut returned);
    }
    let yields = holds_yield(body);
    for value in &returned {
        let text = source.get(value.byte_range())?;
        edits.push(Edit {
            from: value.start_byte(),
            to: value.end_byte(),
            text: wrong(language, text),
        });
    }
    // What a generator returns is seldom read: what it yields is its output.
    if edits.is_empty() || yields {
        edits = vec![do_nothing(language, source, body)?];
    }
    let mut corrupted = source.to_owned();
    for edit in edits.iter().rev() {
        corrupted.replace_range(edit.from..edit.to, &edit.text);
    }
    let mut name = name.to_owned();
    let mut outer = function.parent();
    while let Some(n) = outer {
        if matches!(n.kind(), "class_definition" | "class_declaration" | "class") {
            if let Some(class) = n.child_by_field_name("name") {
                name = format!("{}.{name}", source.get(class.byte_range())?);
            }
            break;
        }
        if is_function(n) {
            break;
        }
        outer = n.parent();
    }
    Some(Function {
        name,
        line: function.start_position().row + 1,
        returns: !returned.is_empty() && !yields,
        corrupted,
    })
}

/// The values `body`'s own `return`s give, less those of functions in it.
fn returns<'a>(body: Node<'a>, out: &mut Vec<Node<'a>>) {
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        if is_function(child) || child.kind().starts_with("class") {
            continue;
        }
        if child.kind() == "return_statement" {
            let mut inside = child.walk();
            let value = child
                .named_children(&mut inside)
                .find(|n| n.kind() != "comment");
            out.extend(value);
            continue;
        }
        returns(child, out);
    }
}

fn holds_yield(body: Node) -> bool {
    let mut cursor = body.walk();
    let found = body.named_children(&mut cursor).any(|child| {
        matches!(child.kind(), "yield" | "yield_expression")
            || (!is_function(child) && holds_yield(child))
    });
    found
}

/// A `return` before anything else in `body`.
fn do_nothing(language: Language, source: &str, body: Node) -> Option<Edit> {
    if language != Language::Python {
        let at = body.start_byte() + 1;
        // Behind a condition, or a type checker may say the rest is dead.
        return Some(Edit {
            from: at,
            to: at,
            text: " if (Number(\"1\")) return;".into(),
        });
    }
    let mut cursor = body.walk();
    let docstring = |n: &Node| {
        n.kind() == "expression_statement" && n.named_child(0).is_some_and(|c| c.kind() == "string")
    };
    let first = body
        .named_children(&mut cursor)
        .find(|n| n.kind() != "comment" && !docstring(n))?;
    let at = first.start_byte();
    let line = source[..at].rfind('\n').map_or(0, |i| i + 1);
    let indent = &source[line..at];
    let text = if indent.trim().is_empty() {
        format!("return\n{indent}")
    } else {
        "return; ".to_owned()
    };
    Some(Edit {
        from: at,
        to: at,
        text,
    })
}

/// `value`, an expression, made wrong when it runs. It is on one line, so
/// every other line keeps its number.
fn wrong(language: Language, value: &str) -> String {
    match language {
        Language::Python => format!(
            "(lambda w: lambda v: w(w, v))(lambda w, v: \
             (not v) if isinstance(v, bool) \
             else v + 1 if isinstance(v, (int, float)) \
             else v + \"~\" if isinstance(v, str) \
             else v + b\"~\" if isinstance(v, bytes) \
             else ({{k: w(w, x) for k, x in v.items()}} or {{\"~\": 1}}) if type(v) is dict \
             else type(v)([w(w, x) for x in v] or [\"~\"]) if type(v) in (list, tuple, set) \
             else \"~\" if v is None else None)(({value}))"
        ),
        Language::JavaScript => format!("({})(({value}))", javascript("v", "")),
        Language::TypeScript | Language::Tsx => {
            format!("(({})(({value})) as never)", javascript("v: any", ": any"))
        }
    }
}

/// The function that makes a value wrong. `v` declares its parameter and
/// `any` its result.
fn javascript(v: &str, any: &str) -> String {
    let pair = if any.is_empty() {
        "[k, x]"
    } else {
        "[k, x]: any"
    };
    format!(
        "function w({v}){any} {{ \
         if (typeof v === \"number\" || typeof v === \"bigint\") return (v{as_any})+(typeof v === \"bigint\" ? BigInt(1){as_any} : 1); \
         if (typeof v === \"string\") return v + \"~\"; \
         if (typeof v === \"boolean\") return !v; \
         if (v == null) return \"~\"; \
         if (Array.isArray(v)) return v.length ? v.map((x) => w(x)) : [\"~\"]; \
         if (typeof v.then === \"function\") return v.then(w); \
         const p = Object.getPrototypeOf(v); \
         if (p !== null && Object.getPrototypeOf(p) !== null) return null; \
         const e = Object.entries(v); \
         return e.length ? Object.fromEntries(e.map(({pair}) => [k, w(x)])) : {{ \"~\": 1 }}; }}",
        as_any = if any.is_empty() { "" } else { " as any" },
    )
}
