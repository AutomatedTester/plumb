//! Services, databases and slices as nodes of the build graph: what moves
//! each one's hash, and which targets that reaches.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use plumb_build::{driver::Driver, graph::Graph, BuildAdapter, Target, TargetKind};
use plumb_protocol::{
    protocol::RunItem,
    tool::{ToolError, ToolResult},
};

/// One suite, `npm:@shop/app`, a client library of its, and pricing's own
/// Python package.
struct Fake(PathBuf);

impl BuildAdapter for Fake {
    fn name(&self) -> &str {
        "fake"
    }
    fn targets(&self) -> ToolResult<Vec<Target>> {
        let target = |id: &str, inputs: &[&str], deps: &[&str]| Target {
            id: id.into(),
            kind: TargetKind::Library,
            inputs: inputs.iter().map(|i| self.0.join(i)).collect(),
            deps: deps.iter().map(|d| d.to_string()).collect(),
            stamps: vec![],
        };
        Ok(vec![
            target("npm:@shop/app", &["app/package.json"], &[]),
            target("npm:@shop/lib", &["lib/index.ts"], &[]),
            target("npm:@shop/other", &["lib/other.ts"], &[]),
            target(
                "py:pricing",
                &["pricing/pyproject.toml", "pricing/app.py"],
                &["py:money"],
            ),
            target("py:money", &["money.py"], &[]),
        ])
    }
    fn build(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        panic!("nothing here is built")
    }
    fn test(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        panic!("nothing here is tested")
    }
}

const TOML: &str = r#"
[services.cart]
start = ["node", "src/server.ts"]
dir = "app/cart"
runtime = "node"
port = 4001
database = "cart"

[services.pricing]
start = ["python", "app.py"]
dir = "pricing"
runtime = "python"
port = 4002

[databases.cart]
engine = "postgres"
migrations = "app/db"
seed = "app/seed.ts#fill"

[slices.all]
services = ["cart", "pricing"]

[slices.cart]
services = ["cart"]

[world]

[[world.overrides]]
tests = "@shop/app::API: *"
slice = "all"

[[world.overrides]]
tests = "@shop/other::*"
slice = "cart"

[build.targets."npm:@shop/app"]
world = true

[build.targets."npm:@shop/other"]
world = true
"#;

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in [
        ("plumb.toml", TOML),
        ("app/package.json", r#"{"name": "@shop/app"}"#),
        (
            "app/cart/src/server.ts",
            "import '../../shared.ts';\nimport '@shop/lib';\nimport '@shop/app';\n",
        ),
        ("app/cart/src/page.html", "<p>"),
        ("app/cart/tapes/a.json", "{}"),
        ("app/cart/dist/built.js", "1"),
        ("app/shared.ts", "import './deeper.ts';"),
        ("app/deeper.ts", ""),
        ("app/test.ts", ""),
        ("app/db/001.sql", "create table a ();"),
        ("app/seed.ts", "import './rows.json';"),
        ("app/rows.json", "[]"),
        ("lib/index.ts", ""),
        ("lib/other.ts", ""),
        ("pricing/pyproject.toml", ""),
        ("pricing/app.py", ""),
        ("money.py", ""),
    ] {
        write(dir.path(), path, text);
    }
    dir
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn graph(root: &Path) -> ToolResult<Graph> {
    Driver::new(root)
        .with_adapter(Fake(root.to_path_buf()))
        .graph()
}

/// The nodes of the three tables, and those of the targets that use them,
/// whose hashes the edit of `path` moves.
fn moved(path: &str, text: &str) -> Vec<String> {
    let dir = repo();
    let hashes = |g: Graph| -> BTreeMap<String, String> {
        g.nodes().map(|n| (n.id.clone(), n.hash.clone())).collect()
    };
    let before = hashes(graph(dir.path()).unwrap());
    write(dir.path(), path, text);
    let after = hashes(graph(dir.path()).unwrap());
    let ours = [
        "service:",
        "slice:",
        "database:",
        "npm:@shop/app",
        "npm:@shop/other",
    ];
    after
        .into_iter()
        .filter(|(id, hash)| before.get(id) != Some(hash))
        .map(|(id, _)| id)
        .filter(|id| ours.iter().any(|o| id.starts_with(o)))
        .collect()
}

const ALL_OF_CART: [&str; 5] = [
    "npm:@shop/app",
    "npm:@shop/other",
    "service:cart",
    "slice:all",
    "slice:cart",
];

#[test]
fn a_change_to_a_service_reaches_the_tests_that_run_it() {
    for path in [
        "app/cart/src/server.ts",
        "app/cart/src/page.html",
        // What it imports from elsewhere in the repository.
        "app/shared.ts",
        "app/deeper.ts",
        "lib/index.ts",
    ] {
        assert_eq!(moved(path, "// changed"), ALL_OF_CART, "{path}");
    }
    // Its tests' tapes, its output and what it does not import are no code
    // of its own. The package it is part of has them as inputs, or not.
    for path in [
        "app/cart/tapes/a.json",
        "app/cart/dist/built.js",
        "app/test.ts",
    ] {
        assert_eq!(moved(path, "// changed"), [""; 0], "{path}");
    }
}

#[test]
fn a_service_that_is_a_package_depends_on_what_that_package_needs() {
    for path in ["pricing/app.py", "money.py"] {
        assert_eq!(
            moved(path, "# changed"),
            ["npm:@shop/app", "service:pricing", "slice:all"],
            "{path}"
        );
    }
}

#[test]
fn a_migration_and_what_seeds_a_database_reach_the_services_on_it() {
    let mut all = ALL_OF_CART.to_vec();
    all.insert(0, "database:cart");
    for path in ["app/db/002.sql", "app/db/001.sql", "app/rows.json"] {
        assert_eq!(moved(path, "// changed"), all, "{path}");
    }
}

#[test]
fn how_a_service_starts_is_part_of_it_and_where_it_listens_is_not() {
    let toml = |from: &str, to: &str| moved("plumb.toml", &TOML.replace(from, to));
    let pricing = ["npm:@shop/app", "service:pricing", "slice:all"];
    let env = "port = 4002\nenv = { VAT = \"25\" }";
    assert_eq!(toml("port = 4002", env), pricing);
    assert_eq!(toml("port = 4002", "port = 5002\nready = \"/up\""), [""; 0]);
}

#[test]
fn a_table_that_names_what_is_not_there_is_refused() {
    for (from, to, wanted) in [
        (
            "database = \"cart\"",
            "database = \"card\"",
            "database card",
        ),
        (
            "[\"cart\", \"pricing\"]",
            "[\"cart\", \"prices\"]",
            "service prices",
        ),
        ("slice = \"all\"", "slice = \"most\"", "slice most"),
        ("dir = \"pricing\"", "dir = \"prices\"", "prices"),
        (
            "dir = \"pricing\"",
            "dir = \"../pricing\"",
            "outside the repository",
        ),
        (
            "migrations = \"app/db\"",
            "migrations = \"app/sql\"",
            "app/sql",
        ),
        ("app/seed.ts#fill", "app/seeds.ts", "app/seeds.ts"),
    ] {
        let dir = repo();
        write(dir.path(), "plumb.toml", &TOML.replacen(from, to, 1));
        let error = graph(dir.path()).unwrap_err();
        assert!(
            matches!(&error, ToolError::Internal(m) if m.contains(wanted)),
            "{error}"
        );
    }
}

#[test]
fn a_slice_s_code_is_named_by_its_node() {
    let dir = repo();
    let driver = Driver::new(dir.path()).with_adapter(Fake(dir.path().to_path_buf()));
    let graph = driver.graph().unwrap();
    let node = graph.node("slice:cart").unwrap();
    assert_eq!(driver.slice_code("cart").unwrap(), node.hash);
    let error = driver.slice_code("card").unwrap_err();
    assert!(matches!(&error, ToolError::Internal(m) if m.contains("slice card")));
}
