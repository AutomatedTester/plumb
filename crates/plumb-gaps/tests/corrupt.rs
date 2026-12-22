//! Corrupted functions, run by the languages' own interpreters.

use std::process::Command;

use plumb_gaps::corrupt::{functions, Function, Language};

/// Every function a change to all of `source` corrupts.
fn all(language: Language, source: &str) -> Vec<Function> {
    functions(language, source, &[(1, usize::MAX)])
        .expect("it parses")
        .functions
}

fn names(language: Language, source: &str, lines: &[(usize, usize)]) -> Vec<String> {
    functions(language, source, lines)
        .expect("it parses")
        .functions
        .into_iter()
        .map(|f| f.name)
        .collect()
}

fn output(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).output().expect(program);
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// What `print` says once the first function in `source` is corrupted.
fn python(source: &str, print: &str) -> String {
    let f = &all(Language::Python, source)[0];
    let code = format!("{}\nprint({print})\n", f.corrupted);
    output("python3", &["-c", &code])
}

fn node(source: &str, print: &str) -> String {
    let f = &all(Language::JavaScript, source)[0];
    let code = format!("{}\nconsole.log(JSON.stringify({print}));\n", f.corrupted);
    output("node", &["--input-type=module", "-e", &code])
}

#[test]
fn what_a_python_function_returns_is_wrong_but_of_the_same_shape() {
    let id = "def f(v):\n    return v\n";
    for (value, wrong) in [
        ("1", "-1"),
        ("0", "1"),
        ("True", "False"),
        ("'ab'", "ba~"),
        ("1e300", "-1e+300"),
        ("float('nan')", "0"),
        ("None", "~"),
        ("[1, 'a']", "[-1, 'a~']"),
        ("(1, 2)", "(-1, -2)"),
        ("{'a': {'b': 1}}", "{'a': {'b': -1}}"),
        ("[]", "['~']"),
        ("object()", "None"),
    ] {
        assert_eq!(python(id, &format!("f({value})")), wrong, "{value}");
    }
}

#[test]
fn every_return_of_a_python_function_is_wrong_and_those_inside_it_are_not() {
    let source = "\
def f(n):
    def inner():
        return 1
    if n > 1:
        return inner(), n
    return n + inner()
";
    assert_eq!(python(source, "f(5), f(0), sep=' '"), "(-1, -5) -1");
    let late = "import asyncio\nasync def f():\n    return await asyncio.sleep(0, 7)\n";
    assert_eq!(python(late, "asyncio.run(f())"), "-7");
}

#[test]
fn a_python_function_that_returns_nothing_does_nothing() {
    let source = "said = []\ndef f():\n    \"\"\"Says it.\"\"\"\n    said.append(1)\n";
    assert_eq!(python(source, "(f(), said)"), "(None, [])");
    let one_line = "said = []\ndef f(): said.append(1)\n";
    assert_eq!(python(one_line, "(f(), said)"), "(None, [])");
    let yields = "def f():\n    yield 1\n    return 3\n";
    assert_eq!(python(yields, "list(f())"), "[]");
}

#[test]
fn what_a_javascript_function_returns_is_wrong_but_of_the_same_shape() {
    let id = "function f(v) { return v; }";
    for (value, wrong) in [
        ("1", "-1"),
        ("0", "1"),
        ("true", "false"),
        ("'ab'", "\"ba~\""),
        ("null", "\"~\""),
        ("[1, 'a']", "[-1,\"a~\"]"),
        ("{ a: { b: 1 } }", "{\"a\":{\"b\":-1}}"),
        ("[]", "[\"~\"]"),
        ("1e300", "-1e+300"),
        ("NaN", "0"),
        ("new Map()", "null"),
    ] {
        assert_eq!(node(id, &format!("f({value})")), wrong, "{value}");
    }
    assert_eq!(node("const f = (v) => ({ v });", "f(1)"), "{\"v\":-1}");
    assert_eq!(node("async function f() { return 1; }", "await f()"), "-1");
    let later = "function f() { return Promise.resolve(1); }";
    assert_eq!(node(later, "await f()"), "-1");
    let fails = "async function f() { return Promise.reject(1); }";
    assert_eq!(node(fails, "await f()"), "\"~\"");
    // One that holds itself, as what a framework makes can.
    let round = "function f() { const a = { n: 1 }; a.a = a; return a; }";
    assert_eq!(node(round, "f().n"), "-1");
    let twice = "function f() { const a = { n: 1 }; return [a, a]; }";
    assert_eq!(node(twice, "f()"), "[{\"n\":-1},{\"n\":-1}]");
    let element = "function f() { return { $$typeof: 1, props: {} }; }";
    assert_eq!(node(element, "f()"), "null");
    let nothing = "const said = []; const f = () => { said.push(1); };";
    assert_eq!(node(nothing, "[f(), said]"), "[null,[]]");
}

#[test]
fn a_corrupted_typescript_function_still_has_its_types() {
    // Node strips types without checking them; `as any` is what lets a
    // checker accept any return type.
    let source = "export function f(a: number): { a: number } { return { a }; }";
    let [f] = &all(Language::TypeScript, source)[..] else {
        panic!()
    };
    assert!(
        f.corrupted.contains(")(({ a })) as any)"),
        "{}",
        f.corrupted
    );
    assert!(all(Language::TypeScript, &f.corrupted)[0].returns);
    assert!(f.returns);
}

#[test]
fn only_functions_a_changed_line_is_in_are_found() {
    let source = "\
import x
class Cart:
    # What it costs.
    def total(self):
        \"\"\"The sum.\"\"\"
        return sum(map(lambda l:
            l.cost, self.lines))

    def empty(self):
        self.lines = []

LIMIT = 5
";
    let at = |line| names(Language::Python, source, &[(line, line)]);
    assert_eq!(at(7), ["Cart.total"], "a callback is its function's");
    assert_eq!(at(10), ["Cart.empty"]);
    for (line, what) in [
        (3, "a comment"),
        (5, "a docstring"),
        (8, "blank"),
        (12, "outside"),
    ] {
        assert_eq!(at(line), [""; 0], "{what}");
    }
    let script = "class Cart {\n  constructor() {\n    this.n = 0;\n  }\n  add = () => {\n    this.n++;\n  };\n}\n";
    assert_eq!(
        names(Language::TypeScript, script, &[(1, 9)]),
        ["Cart.add"],
        "a class needs its constructor"
    );
}

#[test]
fn a_function_is_found_by_the_line_it_starts_on() {
    let source = "export const a = () => {\n  one();\n};\nconst b = () => 1, c = () => 2;\n";
    let at = |line| names(Language::TypeScript, source, &[(line, line)]);
    assert_eq!((at(1), at(2)), (vec!["a".into()], vec!["a".into()]));
    assert_eq!(at(4), ["b", "c"]);
}

#[test]
fn a_file_that_does_not_parse_has_no_functions_to_corrupt() {
    assert_eq!(functions(Language::Python, "def f(:\n", &[(1, 1)]), None);
}

#[test]
fn a_function_that_does_nothing_already_is_left_alone() {
    let python = "def a():\n    pass\ndef b(): ...\ndef c():\n    \"\"\"Later.\"\"\"\n    return\n";
    assert_eq!(all(Language::Python, python), []);
    let script = "const a = () => {};\nfunction b() { /* later */ }\nfunction c() { return; }\n";
    assert_eq!(all(Language::JavaScript, script), []);
}

#[test]
fn a_function_is_named_by_what_it_is_given_to() {
    let source = "\
exports.a = function () { return 1; };
const B = memo(() => { return 1; });
export default () => 1;
";
    let found = names(Language::JavaScript, source, &[(1, 3)]);
    assert_eq!(found, ["exports.a", "B", "default"]);
}

#[test]
fn code_that_runs_outside_functions_is_told_from_what_only_declares() {
    let outside = |language, source: &str| {
        let found = functions(language, source, &[(1, usize::MAX)]).unwrap();
        found.outside
    };
    let declares = "import { a } from \"./a\";\ninterface B {\n  c: number;\n}\ntype D = string;\nexport function f() {\n  a();\n}\n";
    assert_eq!(outside(Language::TypeScript, declares), None);
    assert_eq!(
        outside(Language::TypeScript, "import \"a\";\nconst LIMIT = 5;\n"),
        Some(2)
    );
    let class = "class A {\n  constructor() {\n    this.n = 0;\n  }\n}\n";
    assert_eq!(outside(Language::JavaScript, class), Some(2));
    assert_eq!(outside(Language::Python, "import a\nLIMIT = 5\n"), Some(2));
    let python = "from a import b\ndef f():\n    b()\n";
    assert_eq!(outside(Language::Python, python), None);
}

#[test]
fn lines_that_went_belong_to_the_function_around_them() {
    let python = "\
def f(x):
    # must be positive

    return x


def g(x):
    log(x)
    # last


def h(x):
    return x
";
    // The line after what went, then the one before.
    let gone = |before: usize| names(Language::Python, python, &[(before + 1, before)]);
    assert_eq!(gone(2), ["f"]);
    assert_eq!(gone(3), ["f"]);
    assert_eq!(gone(9), ["g"], "its last statement went");
    assert_eq!(gone(10), [""; 0], "between two functions");
    let js = "class A {\n  constructor() {\n    // set\n  }\n  f() {\n    // check\n    return 1;\n  }\n}\n";
    let found = |before: usize| {
        let found = functions(Language::JavaScript, js, &[(before + 1, before)]).unwrap();
        let names: Vec<String> = found.functions.into_iter().map(|f| f.name).collect();
        (names, found.outside)
    };
    assert_eq!(found(6), (vec!["A.f".to_owned()], None));
    assert_eq!(found(3), (vec![], Some(3)), "a constructor");
}

#[test]
fn a_changed_decorator_is_a_change_to_what_it_decorates() {
    let python = "\
@cache(
    5
)
def f():
    return 1

@frozen
class A:
    pass
";
    let found = |lines| {
        let found = functions(Language::Python, python, &[lines]).unwrap();
        let names: Vec<String> = found.functions.into_iter().map(|f| f.name).collect();
        (names, found.outside)
    };
    assert_eq!(found((1, 1)), (vec!["f".to_owned()], None));
    assert_eq!(found((2, 2)), (vec!["f".to_owned()], None));
    assert_eq!(found((7, 7)), (vec![], Some(7)));
    let ts = "class A {\n  @logged(1)\n  f() {\n    return 1;\n  }\n}\n";
    assert_eq!(names(Language::TypeScript, ts, &[(2, 2)]), ["A.f"]);
}

#[test]
fn a_function_can_give_nothing_or_stay_the_same_too() {
    // What each form of the first function gives, and what is said of it.
    let forms = |language, source: &str, run: &dyn Fn(&str) -> String| {
        let f = &all(language, source)[0];
        let silent = f.silent.as_ref().unwrap();
        [&f.same, &silent.after_all, &silent.at_once[0]].map(|text| run(text))
    };
    let python = |text: &str| {
        let code = format!("said = []\n{text}\nprint(f(1), said)\n");
        output("python3", &["-c", &code])
    };
    let source = "def f(v):\n    return said.append(v) or v\n";
    assert_eq!(
        forms(Language::Python, source, &python),
        ["1 [1]", "None [1]", "None []"]
    );
    let node = |text: &str| {
        let code = format!("const said = [];\n{text}\nconsole.log(String(await f(1)), said);");
        output("node", &["--input-type=module", "-e", &code])
    };
    for source in [
        "function f(v) { return said.push(v), v; }",
        "const f = (v) => (said.push(v), v);",
        "async function f(v) { return Promise.resolve(said.push(v)); }",
    ] {
        assert_eq!(
            forms(Language::JavaScript, source, &node),
            ["1 [ 1 ]", "undefined [ 1 ]", "undefined []"],
            "{source}"
        );
    }
    // One that gives nothing anyway.
    let f = &all(Language::JavaScript, "function f() { said.push(1); }")[0];
    assert!(f.silent.is_none() && f.same != f.corrupted);
}

#[test]
fn only_what_changed_of_a_function_is_wrong() {
    let source = "\
function f(n) {
  if (n > 9) {
    return 9;
  }
  return n;
}
";
    let of = |lines| {
        let found = functions(Language::JavaScript, source, &[lines]).unwrap();
        let f = &found.functions[0];
        let code = format!("{}\nconsole.log(f(10), f(1));", f.corrupted);
        (f.line, output("node", &["-e", &code]))
    };
    assert_eq!(of((3, 3)), (3, "-9 1".into()));
    assert_eq!(of((5, 5)), (5, "9 -1".into()));
    assert_eq!(of((2, 2)), (1, "-9 -1".into()), "either can be wrong");
    assert_eq!(of((1, 6)), (1, "-9 -1".into()));
}

#[test]
fn a_comparison_made_wrong_sorts_differently() {
    let by = "const by = (a, b) => a - b;";
    assert_eq!(node(by, "[1, 3, 2].sort(by)"), "[3,2,1]");
    let key = "def key(w):\n    return w\n";
    assert_eq!(python(key, "sorted(['ab', 'ba'], key=key)"), "['ba', 'ab']");
}

#[test]
fn a_callback_is_no_function_of_what_its_result_is_called() {
    let source = "\
export function f(all) {
  const paid = all.filter((x) => x.paid);
  const kept = memo((x) => x);
  return { go: () => paid, kept };
}
";
    let at = |line| names(Language::JavaScript, source, &[(line, line)]);
    assert_eq!(at(2), ["f"]);
    assert_eq!(at(3), ["kept"]);
    assert_eq!(at(4), ["f", "go"]);
    let source = "function f(a) {\n  if (a) return { go: () => 1 };\n  return a;\n}\n";
    assert_eq!(names(Language::JavaScript, source, &[(2, 2)]), ["f", "go"]);
}

#[test]
fn what_only_declares_is_no_code_and_a_python_constructor_is_one() {
    let source = "\
export interface A {}
export type B = string;
export abstract class C {
  abstract f(): void;
}
export function g(a: string): string;
export function g(a: any) {
  return a;
}
export { g as h };
export * from \"./other\";
";
    let found = functions(Language::TypeScript, source, &[(1, 99)]).unwrap();
    assert_eq!(found.outside, None);
    for source in [
        "export const LIMIT = 5;\n",
        "export enum Color { Red = 5 }\n",
        "export default 5;\n",
        "export = five;\n",
    ] {
        let found = functions(Language::TypeScript, source, &[(1, 1)]).unwrap();
        assert_eq!(found.outside, Some(1), "{source}");
    }
    let source = "class A:\n    def __init__(self):\n        self.a = 1\n";
    let found = functions(Language::Python, source, &[(3, 3)]).unwrap();
    assert_eq!((found.functions, found.outside), (vec![], Some(3)));
}

#[test]
fn a_changed_comment_in_a_return_is_no_change_to_it() {
    let source = "\
function f(n) {
  const m = n + 1;
  if (n > 9) return {
    // Many.
    m,
  };
  return m;
}
";
    let of = |lines: &[(usize, usize)]| {
        let found = functions(Language::JavaScript, source, lines).unwrap();
        found.functions[0].line
    };
    assert_eq!(of(&[(2, 2), (4, 4)]), 1);
    assert_eq!(of(&[(2, 2), (5, 5)]), 3);
    let yields = "def f():\n    yield 1\n    if x:\n        return 1\n    return 2\n";
    let found = functions(Language::Python, yields, &[(5, 5)]).unwrap();
    assert_eq!(found.functions[0].line, 1);
}
