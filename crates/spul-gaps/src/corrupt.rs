//! Corrupting one function's output in its source: what it returns comes
//! out wrong but of the same shape (a number with the other sign, a string
//! backwards and longer, a list or object with each value wrong), and a
//! function that returns nothing does nothing. The order of numbers or
//! strings changes too, or a test of a sort would not notice.

use tree_sitter::{Node, Parser};

/// A language whose functions can be corrupted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Ruby,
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
            "rb" | "rake" => Language::Ruby,
            _ => return None,
        })
    }

    fn grammar(self) -> tree_sitter::Language {
        match self {
            Language::Python => tree_sitter_python::LANGUAGE.into(),
            Language::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Language::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Language::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Language::Ruby => tree_sitter_ruby::LANGUAGE.into(),
        }
    }
}

/// A function some changed line is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// Its name, after its class's if it is a method: `Cart.total`.
    pub name: String,
    /// The line it starts on, from 1, or that of its first `return` that
    /// changed, if others did not and are left as they are.
    pub line: usize,
    /// Whether it returns a value, so what it returns is corrupted;
    /// otherwise it is made to do nothing.
    pub returns: bool,
    /// The whole file, with only this function's output corrupted.
    pub corrupted: String,
    /// The file changed at the same places, in much the same words, so that
    /// it does what it did: whatever fails with this reads the code and
    /// does not run it, as a linter does.
    pub same: String,
    /// When it returns a value, two more ways for it to be wrong.
    pub silent: Option<Silent>,
}

/// A function that gives nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Silent {
    /// It still does what it does before that.
    pub after_all: String,
    /// It does nothing. A second form gives a promise of nothing, for a
    /// caller that would fail on anything else.
    pub at_once: Vec<String>,
    /// Whether that is so of all of it, and not only where it changed.
    pub whole: bool,
}

/// What changed lines are in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The functions, each with its output corrupted, as they come.
    pub functions: Vec<Function>,
    /// The first changed line of code that is in none of them: outside
    /// functions, or in a constructor. Imports and types are not counted,
    /// as they do nothing.
    pub outside: Option<usize>,
}

/// The named functions of `source` that hold a line of `changed` (first and
/// last lines, from 1), and the code that is in none. Where lines went, a
/// change is the line after them and then the one before, and belongs to the
/// function around both. A line in a callback belongs to the named function
/// around it, a decorator's to what it decorates; blank lines and comments
/// belong to none. `None` when `source` does not parse.
pub fn functions(language: Language, source: &str, changed: &[(usize, usize)]) -> Option<Found> {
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
    let mut outside = None;
    // A class cannot be made without its constructor, so doing nothing
    // is not an output it could have.
    let is_constructor = |f: &Node| match f.kind() {
        "method_definition" => named(*f, source) == Some("constructor"),
        "function_definition" => matches!(named(*f, source), Some("__init__" | "__new__")),
        "method" => named(*f, source) == Some("initialize"),
        _ => false,
    };
    // The changed lines that hold code.
    let mut code = Vec::new();
    let mut changed = changed.to_vec();
    for (after, before) in &mut changed {
        if after <= before {
            continue;
        }
        let around =
            |f: &&Node| f.start_position().row < *before && f.end_position().row + 1 >= *after;
        match all.iter().rfind(around) {
            Some(f) if is_constructor(f) => outside = outside.or(Some(*before)),
            Some(f) if !found.contains(f) => found.push(*f),
            Some(_) => {}
            // A Python function ends with its last statement, which may be
            // what went: then it is around the line before.
            None if language == Language::Python => {
                let lines: Vec<&str> = source.lines().take(*before).collect();
                let comment = |l: &&&str| l.starts_with([' ', '\t']) && l.trim().starts_with('#');
                let up = lines.iter().rev().take_while(comment).count();
                *before -= up;
                *after = *before;
            }
            None => {}
        }
    }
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
        code.push(number);
        if let Some(of) = node.and_then(decorated) {
            match is_function(of) && !is_constructor(&of) {
                true if found.contains(&of) => {}
                true => found.push(of),
                false => outside = outside.or(Some(number)),
            }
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
        // `return { go: () => 1 }` is a line of both.
        let mut returned = Vec::new();
        if let Some(body) = around.and_then(|f| f.child_by_field_name("body")) {
            returns(language, source, body, &mut returned);
        }
        let starts_here = |v: &Node| returned_from(*v) == i;
        let of_line: Vec<Node> = match starts.is_empty() || returned.iter().any(starts_here) {
            true => around.copied().into_iter().chain(starts).collect(),
            false => starts,
        };
        let does_something =
            of_line.is_empty() && node.is_some_and(|n| runs(language, source, n, root));
        if does_something || of_line.iter().any(is_constructor) {
            outside = outside.or(Some(number));
        }
        for f in of_line.into_iter().filter(|f| !is_constructor(f)) {
            if !found.contains(&f) {
                found.push(f);
            }
        }
    }
    found.sort_by_key(Node::start_byte);
    Some(Found {
        functions: found
            .into_iter()
            .filter_map(|f| corrupt(language, source, f, &code))
            .collect(),
        outside,
    })
}

/// Whether the code at `node`, outside any function, does something when it
/// runs: not an import, a type, a function's or class's own line, or a
/// closing bracket.
fn runs(language: Language, source: &str, node: Node, root: Node) -> bool {
    // Words that are methods in Ruby and that only declare.
    if language == Language::Ruby
        && matches!(
            &source[node.byte_range()],
            "private" | "protected" | "public" | "module_function" | "require" | "require_relative"
        )
    {
        return false;
    }
    if !node.is_named()
        && matches!(
            node.kind(),
            "}" | ")" | "]" | "};" | ";" | "class" | "abstract" | "@" | "module" | "end"
        )
    {
        return false;
    }
    // The word itself: what it exports counts.
    if node.kind() == "export" {
        let Some(of) = node.parent() else {
            return false;
        };
        return match of.child_by_field_name("declaration") {
            Some(what) => !matches!(
                what.kind(),
                "interface_declaration"
                    | "type_alias_declaration"
                    | "ambient_declaration"
                    | "function_signature"
                    | "function_declaration"
                    | "generator_function_declaration"
                    | "class_declaration"
                    | "abstract_class_declaration"
            ),
            None => {
                let mut cursor = of.walk();
                let assigns = of.children(&mut cursor).any(|c| c.kind() == "=");
                assigns || of.child_by_field_name("value").is_some()
            }
        };
    }
    let mut node = Some(node);
    while let Some(n) = node.filter(|n| *n != root) {
        if matches!(
            n.kind(),
            "import_statement"
                | "import_from_statement"
                | "future_import_statement"
                | "interface_declaration"
                | "type_alias_declaration"
                | "ambient_declaration"
                | "function_signature"
                | "method_signature"
                | "abstract_method_signature"
                | "type_alias_statement"
                | "export_clause"
        ) {
            return false;
        }
        node = n.parent();
    }
    true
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

/// What the decorator that `node` is in decorates.
fn decorated(node: Node) -> Option<Node> {
    let mut decorator = node;
    while decorator.kind() != "decorator" {
        decorator = decorator.parent()?;
    }
    let mut next = decorator.next_named_sibling();
    while let Some(n) = next.filter(|n| matches!(n.kind(), "decorator" | "comment")) {
        next = n.next_named_sibling();
    }
    next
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
            | "method"
            | "singleton_method"
    )
}

/// Whether a call is of a method that uses the function it is given and does
/// not make another of it: `const paid = all.filter((x) => x.paid)` gives
/// `paid` no function.
fn only_uses(call: Node, source: &str) -> bool {
    let method = call
        .child_by_field_name("function")
        .and_then(|f| f.child_by_field_name("property"))
        .and_then(|p| source.get(p.byte_range()));
    matches!(
        method,
        Some(
            "map"
                | "flatMap"
                | "filter"
                | "find"
                | "findIndex"
                | "findLast"
                | "findLastIndex"
                | "some"
                | "every"
                | "reduce"
                | "reduceRight"
                | "forEach"
                | "sort"
                | "toSorted"
                | "from"
                | "then"
                | "catch"
                | "finally"
                | "replace"
                | "replaceAll"
        )
    )
}

/// The name a function has: its own, or that of the variable, property or
/// class field it is the value of. `None` for any other node.
fn named<'a>(node: Node, source: &'a str) -> Option<&'a str> {
    if node.kind() == "lambda" {
        return named_by_symbol(node, source);
    }
    if !is_function(node) {
        return None;
    }
    let own = node.child_by_field_name("name");
    let name = own.or_else(|| {
        let mut parent = node.parent()?;
        // `const Cart = memo(() => ...)`.
        while matches!(parent.kind(), "arguments" | "parenthesized_expression")
            || (parent.kind() == "call_expression"
                && matches!(
                    parent.parent().map(|p| p.kind()),
                    Some("arguments" | "variable_declarator")
                ))
        {
            if parent.kind() == "call_expression" && only_uses(parent, source) {
                return None;
            }
            parent = parent.parent()?;
        }
        if parent.kind() == "export_statement" {
            // `export default () => ...`: the word names it.
            let mut cursor = parent.walk();
            let word = parent.children(&mut cursor).find(|c| c.kind() == "default");
            return word;
        }
        let field = match parent.kind() {
            "assignment_expression" => "left",
            "variable_declarator" | "public_field_definition" => "name",
            "field_definition" => "property",
            "pair" => "key",
            _ => return None,
        };
        parent.child_by_field_name(field)
    })?;
    source.get(name.byte_range())
}

/// `scope :paid, -> { ... }` makes a method called `paid` of Ruby's lambda.
fn named_by_symbol<'a>(lambda: Node, source: &'a str) -> Option<&'a str> {
    let arguments = lambda.parent().filter(|p| p.kind() == "argument_list")?;
    let first = arguments
        .named_child(0)
        .filter(|n| n.kind() == "simple_symbol")?;
    source.get(first.start_byte() + 1..first.end_byte())
}

/// Text to put at a place in the source, instead of what is there.
struct Edit {
    from: usize,
    to: usize,
    text: String,
}

/// `function` with its output corrupted: only where it returns on one of the
/// lines `changed`, if it does, as a test of the rest would hide that none
/// checks what is new.
fn corrupt(
    language: Language,
    source: &str,
    function: Node,
    changed: &[usize],
) -> Option<Function> {
    let name = named(function, source)?;
    let body = function.child_by_field_name("body")?;
    let mut returned = Vec::new();
    let is_expression = function.kind() == "arrow_function" && body.kind() != "statement_block";
    if is_expression {
        returned.push(body);
    } else {
        returns(language, source, body, &mut returned);
    }
    let is_changed = |value: &Node| {
        let (from, to) = (returned_from(*value) + 1, value.end_position().row + 1);
        changed.iter().any(|line| (from..=to).contains(line))
    };
    let mut line = function.start_position().row + 1;
    let new: Vec<Node> = returned.iter().copied().filter(is_changed).collect();
    // Ruby's calls the block it was given.
    let yields = language != Language::Ruby && holds_yield(body);
    let whole = yields || new.is_empty() || new.len() == returned.len();
    if !whole {
        line = returned_from(new[0]) + 1;
        returned = new;
    }
    let with = |edits: Vec<Edit>| {
        let mut text = source.to_owned();
        for edit in edits.iter().rev() {
            text.replace_range(edit.from..edit.to, &edit.text);
        }
        text
    };
    let each = |made: &dyn Fn(&str) -> String| {
        let edit = |value: &Node| Edit {
            from: value.start_byte(),
            to: value.end_byte(),
            text: made(&value_of(*value, source)),
        };
        with(returned.iter().map(edit).collect())
    };
    // What a generator returns is seldom read: what it yields is its output.
    let gives = !returned.is_empty() && !yields;
    let (corrupted, same, silent) = if gives {
        let mut at_once = Vec::new();
        // `def total = 1` has no statements to put one before.
        let is_expression =
            is_expression || (language == Language::Ruby && body.kind() != "body_statement");
        for value in nothing(language) {
            at_once.push(match is_expression || !whole {
                // What it holds stays, or a compiler may say a name in it
                // is not used.
                true if language == Language::Python => {
                    each(&|v| format!("({value} if True else ({v}))"))
                }
                true if language == Language::Ruby => {
                    each(&|v| format!("(true ? {value} : ({v}))"))
                }
                true => each(&|v| format!("(Number(\"1\") ? {value} : ({v}))")),
                false => with(vec![first(language, source, body, true, value)?]),
            });
        }
        let silent = Silent {
            after_all: each(&|v| silenced(language, v)),
            at_once,
            whole,
        };
        (
            each(&|v| wrong(language, v, false)),
            each(&|v| wrong(language, v, true)),
            Some(silent),
        )
    } else {
        if is_empty(body) {
            return None;
        }
        (
            with(vec![first(language, source, body, true, "")?]),
            with(vec![first(language, source, body, false, "")?]),
            None,
        )
    };
    let mut name = name.to_owned();
    let mut outer = function.parent();
    while let Some(n) = outer {
        if matches!(
            n.kind(),
            "class_definition" | "class_declaration" | "class" | "module"
        ) {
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
        line,
        returns: gives,
        corrupted,
        same,
        silent,
    })
}

/// The line a value is returned on, from 0: that of its `return`, which can
/// be on a line before it.
fn returned_from(value: Node) -> usize {
    let of = value.parent().filter(|p| {
        // Ruby has the value of the last statement, with no word for it.
        !matches!(
            p.kind(),
            "body_statement"
                | "block_body"
                | "then"
                | "else"
                | "begin"
                | "if_modifier"
                | "unless_modifier"
        )
    });
    of.unwrap_or(value).start_position().row
}

/// The source of a returned value, as one expression: Ruby's `return 1, 2`
/// is a list.
fn value_of(value: Node, source: &str) -> String {
    let text = &source[value.byte_range()];
    if value.kind() != "argument_list" {
        return text.to_owned();
    }
    let mut cursor = value.walk();
    let kinds: Vec<&str> = value
        .named_children(&mut cursor)
        .map(|n| n.kind())
        .collect();
    match kinds[..] {
        ["pair" | "hash_splat_argument", ..] => format!("{{{text}}}"),
        [one] if one != "splat_argument" => text.to_owned(),
        _ => format!("[{text}]"),
    }
}

/// The values `body` gives: those of its own `return`s, less those of
/// functions in it, and in Ruby those of its last statement too.
fn returns<'a>(language: Language, source: &str, body: Node<'a>, out: &mut Vec<Node<'a>>) {
    returned(body, out);
    if language != Language::Ruby {
        return;
    }
    let mut last = Vec::new();
    last_values(source, body, &mut last);
    // One that holds a `return`, as a block may, is wrong there.
    last.retain(|l| {
        !out.iter()
            .any(|r| l.start_byte() <= r.start_byte() && r.end_byte() <= l.end_byte())
    });
    out.extend(last);
    out.sort_by_key(Node::start_byte);
}

/// The values a Ruby statement can come to: the last of each of its
/// branches.
fn last_values<'a>(source: &str, node: Node<'a>, out: &mut Vec<Node<'a>>) {
    let mut cursor = node.walk();
    match node.kind() {
        "body_statement" | "block_body" | "begin" | "then" | "else" | "block" | "do_block" => {
            let children: Vec<Node> = node.named_children(&mut cursor).collect();
            let part = |kind: &str| children.iter().rfind(|n| n.kind() == kind);
            let is_statement = |n: &&Node| {
                !matches!(
                    n.kind(),
                    "comment"
                        | "heredoc_body"
                        | "empty_statement"
                        | "rescue"
                        | "else"
                        | "ensure"
                        | "block_parameters"
                )
            };
            // What follows a body that raised nothing.
            let last = part("else").or_else(|| children.iter().rfind(is_statement));
            for of in last
                .into_iter()
                .chain(children.iter().filter(|n| n.kind() == "rescue"))
            {
                last_values(source, *of, out);
            }
        }
        "if" | "unless" | "elsif" => {
            for field in ["consequence", "alternative"] {
                if let Some(branch) = node.child_by_field_name(field) {
                    last_values(source, branch, out);
                }
            }
        }
        "case" | "case_match" => {
            for branch in node.named_children(&mut cursor) {
                if matches!(branch.kind(), "when" | "in_clause" | "else") {
                    last_values(source, branch, out);
                }
            }
        }
        "when" | "in_clause" | "rescue" | "if_modifier" | "unless_modifier" => {
            if let Some(body) = node.child_by_field_name("body") {
                last_values(source, body, out);
            }
        }
        // These give nothing, or go elsewhere.
        "return" | "while" | "until" | "for" | "while_modifier" | "until_modifier" | "break"
        | "next" | "redo" | "retry" | "alias" | "undef" | "class" | "module" => {}
        _ => {
            let method = node.child_by_field_name("method").unwrap_or(node);
            if !matches!(&source[method.byte_range()], "raise" | "fail") {
                out.push(node);
            }
        }
    }
}

/// The values of the `return`s in `body`, less those of functions in it.
fn returned<'a>(body: Node<'a>, out: &mut Vec<Node<'a>>) {
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        if is_function(child) || child.kind().starts_with("class") {
            continue;
        }
        if matches!(child.kind(), "return_statement" | "return") {
            let mut inside = child.walk();
            let value = child
                .named_children(&mut inside)
                .find(|n| n.kind() != "comment");
            out.extend(value);
            continue;
        }
        returned(child, out);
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

/// Whether a function with this body does nothing as it is.
fn is_empty(body: Node) -> bool {
    let mut cursor = body.walk();
    let empty = body.named_children(&mut cursor).all(|n| match n.kind() {
        "comment" | "pass_statement" | "empty_statement" => true,
        "return_statement" => n.named_child_count() == 0,
        "expression_statement" => n
            .named_child(0)
            .is_some_and(|c| matches!(c.kind(), "string" | "ellipsis")),
        _ => false,
    });
    empty
}

/// A `return` of `value` before anything else in `body`, or if it is not to
/// `end` there, what looks like one.
fn first(language: Language, source: &str, body: Node, end: bool, value: &str) -> Option<Edit> {
    if language == Language::Ruby {
        // Behind a condition, or Ruby warns that the rest is not reached.
        let at = match body.kind() {
            "block" | "do_block" => body.child_by_field_name("body")?.start_byte(),
            _ => body.start_byte(),
        };
        return Some(Edit {
            from: at,
            to: at,
            text: format!("return {value} if {end}; ").replace("  ", " "),
        });
    }
    if language != Language::Python {
        let at = body.start_byte() + 1;
        // Behind a condition, or a type checker may say the rest is dead.
        return Some(Edit {
            from: at,
            to: at,
            text: format!(
                " if (Number(\"{}\")) return {value};",
                if end { 1 } else { 0 }
            )
            .replace("return ;", "return;"),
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
    let word = if end { "return" } else { "pass" };
    let text = if indent.trim().is_empty() {
        format!("{word}\n{indent}")
    } else {
        format!("{word}; ")
    };
    Some(Edit {
        from: at,
        to: at,
        text,
    })
}

/// No value, and a promise of none.
fn nothing(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => &["None"],
        Language::Ruby => &["nil"],
        Language::JavaScript => &["undefined", "Promise.resolve()"],
        Language::TypeScript | Language::Tsx => {
            &["(undefined as any)", "(Promise.resolve() as any)"]
        }
    }
}

/// `value` worked out, and then not given.
fn silenced(language: Language, value: &str) -> String {
    let drop = "return v && typeof v.then === \"function\" ? v.then(() => undefined) : undefined;";
    match language {
        Language::Python => format!("(lambda v: None)(({value}))"),
        Language::Ruby => format!("->(_) {{ nil }}.(({value}))"),
        Language::JavaScript => format!("(function (v) {{ {drop} }})(({value}))"),
        Language::TypeScript | Language::Tsx => {
            format!("((function (v: any): any {{ {drop} }})(({value})) as any)")
        }
    }
}

/// `value`, an expression, made wrong when it runs, or kept the `same`. It
/// is on one line, so every other line keeps its number.
fn wrong(language: Language, value: &str, same: bool) -> String {
    match language {
        Language::Python => format!(
            "(lambda w: lambda v: {}w(w, v, ()))(lambda w, v, s: \
             v if id(v) in s \
             else (not v) if isinstance(v, bool) \
             else (1 if v == 0 else -v if v == v else 0) if isinstance(v, (int, float)) \
             else v[::-1] + \"~\" if isinstance(v, str) \
             else v[::-1] + b\"~\" if isinstance(v, bytes) \
             else ({{k: w(w, x, s + (id(v),)) for k, x in v.items()}} or {{\"~\": 1}}) \
             if type(v) is dict \
             else type(v)([w(w, x, s + (id(v),)) for x in v] or [\"~\"]) if type(v) in (list, tuple, set) \
             else \"~\" if v is None else None)(({value}))",
            if same { "v if True else " } else { "" }
        ),
        Language::Ruby => format!(
            "->(w, v) {{ {}w.(w, v, {{}}) }}.(->(w, v, s) {{ \
             case v \
             when true, false then !v \
             when nil then \"~\" \
             when Numeric then v == v ? (v.zero? ? 1 : -v) : 0 \
             when Symbol then :\"#{{v.to_s.reverse}}~\" \
             when String then v.reverse + \"~\" \
             when Array then s[v.object_id] || begin; \
             a = s[v.object_id] = []; v.each {{ |x| a << w.(w, x, s) }}; a << \"~\" if v.empty?; a; end \
             when Hash then s[v.object_id] || begin; \
             h = s[v.object_id] = {{}}; v.each {{ |k, x| h[k] = w.(w, x, s) }}; h[\"~\"] = 1 if v.empty?; h; end \
             else defined?(Set) && Set === v ? Set.new(w.(w, v.to_a, s)) : nil end }}, ({value}))",
            if same { "next v if true; " } else { "" }
        ),
        Language::JavaScript => {
            format!("({})(({value}))", javascript("v", "", same))
        }
        Language::TypeScript | Language::Tsx => {
            format!(
                "(({})(({value})) as any)",
                javascript("v: any", ": any", same)
            )
        }
    }
}

/// The function that makes a value wrong. `v` declares its parameter and
/// `any` its result.
fn javascript(v: &str, any: &str, same: bool) -> String {
    let keep = if same {
        "if (Number(\"1\")) return v; "
    } else {
        ""
    };
    format!(
        "function w({v}, s{any} = new Map()){any} {{ {keep}\
         if (typeof v === \"number\") return v === 0 ? 1 : v === v ? -v : 0; \
         if (typeof v === \"bigint\") return ~v; \
         if (typeof v === \"string\") return [...v].reverse().join(\"\") + \"~\"; \
         if (typeof v === \"boolean\") return !v; \
         if (v == null) return \"~\"; \
         if (s.has(v)) return s.get(v); \
         if (Array.isArray(v)) {{ \
         const a{any} = v.length ? [] : [\"~\"]; s.set(v, a); \
         for (const x of v) a.push(w(x, s)); return a; }} \
         if (typeof v.then === \"function\") return v.then((x{any}) => w(x, s), () => \"~\"); \
         if (v.$$typeof) return null; \
         const p = Object.getPrototypeOf(v); \
         if (p !== null && Object.getPrototypeOf(p) !== null) return null; \
         const o{any} = Object.keys(v).length ? {{}} : {{ \"~\": 1 }}; s.set(v, o); \
         for (const k of Object.keys(v)) o[k] = w(v[k], s); return o; }}",
    )
}
