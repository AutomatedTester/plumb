//! The TypeScript adapter: npm workspace packages, with edges from their
//! declared dependencies and from the imports in their sources. Builds run
//! each package's `build` script (its own `tsc`); tests run its `test`
//! script with `node:test` reporting JUnit.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use plumb_protocol::{
    protocol::RunItem,
    tool::{ToolError, ToolResult},
};

use crate::{BuildAdapter, Target};

/// Files at the workspace root that feed every package's hash.
pub const ROOT_INPUTS: &[&str] = &[
    "package.json",
    "package-lock.json",
    "tsconfig.base.json",
    "tsconfig.json",
];

/// Source extensions scanned for imports.
pub const SOURCE_EXTENSIONS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

#[derive(Debug, Clone)]
pub struct Npm {
    root: PathBuf,
    npm: OsString,
}

impl Npm {
    pub fn new(root: impl Into<PathBuf>) -> Npm {
        Npm {
            root: root.into(),
            npm: "npm".into(),
        }
    }
}

impl BuildAdapter for Npm {
    fn name(&self) -> &str {
        "npm"
    }

    fn targets(&self) -> ToolResult<Vec<Target>> {
        todo!()
    }

    fn build(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let _ = targets;
        todo!()
    }

    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let _ = targets;
        todo!()
    }
}

/// The module specifiers a source file imports, re-exports or requires, in
/// order of appearance.
pub fn imports(source: &str) -> Vec<String> {
    let _ = source;
    todo!()
}

/// The package a bare specifier names: `@scope/name` or `name`, without any
/// subpath. `None` for relative and absolute specifiers.
pub fn package_of(specifier: &str) -> Option<&str> {
    let _ = specifier;
    let _ = (Path::new(""), ToolError::Internal(String::new()));
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TargetKind;
    use plumb_protocol::protocol::ItemOutcome;
    use std::fs;

    fn write(root: &Path, p: &str, c: &str) {
        let p = root.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, c).unwrap();
    }

    /// `@x/a` with tests; `@x/b` imports `@x/a` without declaring it;
    /// `cli` declares `@x/b` and has no scripts.
    fn workspace() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(
            r,
            "package.json",
            r#"{"name":"root","private":true,"workspaces":["packages/*","tools/cli"]}"#,
        );
        write(r, "tsconfig.base.json", "{}");
        write(
            r,
            "packages/a/package.json",
            r#"{"name":"@x/a","type":"module","scripts":{"build":"node -e \"\"","test":"node --test"}}"#,
        );
        write(r, "packages/a/src/index.ts", "export const a = 1;\n");
        write(
            r,
            "packages/a/test/a.test.mjs",
            "import test from 'node:test';\nimport assert from 'node:assert';\n\
             test('adds', () => assert.equal(1 + 1, 2));\n\
             test('breaks', () => assert.equal(1, 2));\n",
        );
        write(r, "packages/a/node_modules/dep/index.js", "junk");
        write(r, "packages/a/dist/index.js", "built");
        write(
            r,
            "packages/b/package.json",
            r#"{"name":"@x/b","scripts":{"build":"node -e \"process.exit(3)\""}}"#,
        );
        write(
            r,
            "packages/b/src/index.ts",
            "import { a } from \"@x/a/deep\";\nimport fs from 'node:fs';\nexport const b = a;\n",
        );
        write(
            r,
            "tools/cli/package.json",
            r#"{"name":"cli","bin":{"cli":"cli.js"},"dependencies":{"@x/b":"*","left-pad":"1"}}"#,
        );
        write(r, "tools/cli/cli.js", "");
        t
    }

    fn sorted_targets(root: &Path) -> Vec<Target> {
        let mut t = Npm::new(root).targets().unwrap();
        t.sort_by(|a, b| a.id.cmp(&b.id));
        t
    }

    fn rel(root: &Path, p: &Path) -> String {
        p.strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/")
    }

    #[test]
    fn reads_packages_edges_and_inputs_from_the_workspace() {
        let t = workspace();
        let targets = sorted_targets(t.path());
        let ids: Vec<_> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["npm:@x/a", "npm:@x/b", "npm:cli"]);

        let (a, b, cli) = (&targets[0], &targets[1], &targets[2]);
        assert!(a.deps.is_empty());
        assert_eq!(b.deps, ["npm:@x/a"], "import edge");
        assert_eq!(cli.deps, ["npm:@x/b"], "declared edge");
        assert_eq!(a.kind, TargetKind::Library);
        assert_eq!(cli.kind, TargetKind::Binary);

        let inputs: Vec<_> = a.inputs.iter().map(|p| rel(t.path(), p)).collect();
        assert_eq!(
            inputs,
            [
                "package.json",
                "packages/a/package.json",
                "packages/a/src/index.ts",
                "packages/a/test/a.test.mjs",
                "tsconfig.base.json",
            ]
        );
    }

    #[test]
    fn import_cycles_are_kept_for_the_graph_to_collapse() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(r, "package.json", r#"{"workspaces":["p/*"]}"#);
        write(r, "p/a/package.json", r#"{"name":"a"}"#);
        write(r, "p/a/index.js", "require('b')");
        write(r, "p/b/package.json", r#"{"name":"b"}"#);
        write(r, "p/b/index.js", "export * from 'a';");
        let targets = sorted_targets(r);
        assert_eq!(targets[0].deps, ["npm:b"]);
        assert_eq!(targets[1].deps, ["npm:a"]);
        let g = crate::graph::Graph::new(r, &targets).unwrap();
        assert_eq!(g.node_of("npm:a").unwrap().id, "npm:a+npm:b");
    }

    #[test]
    fn a_root_without_workspaces_is_a_tool_error() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "package.json", r#"{"name":"solo"}"#);
        assert!(matches!(
            Npm::new(t.path()).targets(),
            Err(ToolError::Internal(m)) if m.contains("workspaces")
        ));
    }

    #[test]
    fn finds_every_kind_of_import() {
        let src = r#"
            import a from "a";
            import { b } from 'b/sub';
            import 'side-effect';
            export * from "@s/c";
            export { d } from '@s/d/deep/x.js';
            const e = await import('e');
            const f = require ( "f" );
            import type { G } from "g";
            const notAnImport = "from";
            myimport("nope");
            import x from './local';
        "#;
        assert_eq!(
            imports(src),
            [
                "a",
                "b/sub",
                "side-effect",
                "@s/c",
                "@s/d/deep/x.js",
                "e",
                "f",
                "g",
                "./local",
            ]
        );
    }

    #[test]
    fn names_the_package_of_a_specifier() {
        assert_eq!(package_of("a"), Some("a"));
        assert_eq!(package_of("a/b/c"), Some("a"));
        assert_eq!(package_of("@s/n"), Some("@s/n"));
        assert_eq!(package_of("@s/n/deep"), Some("@s/n"));
        assert_eq!(package_of("./x"), None);
        assert_eq!(package_of("../x"), None);
        assert_eq!(package_of("/abs"), None);
        assert_eq!(package_of("@broken"), None);
    }

    #[test]
    fn reads_the_plumb_repo_itself() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = root.canonicalize().unwrap();
        let ids: Vec<_> = sorted_targets(&root).into_iter().map(|t| t.id).collect();
        for id in [
            "npm:@plumb/client",
            "npm:@plumb/liveview",
            "npm:@plumb/probe-web",
        ] {
            assert!(ids.contains(&id.to_string()), "{id} in {ids:?}");
        }
    }

    #[test]
    fn tests_report_each_node_test_case() {
        let t = workspace();
        let items = Npm::new(t.path()).test(&["npm:@x/a".into()]).unwrap();
        let got: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
        assert_eq!(
            got,
            [
                ("@x/a::adds", ItemOutcome::Pass),
                ("@x/a::breaks", ItemOutcome::Fail)
            ]
        );
        assert!(items[1].reason.is_some());
    }

    #[test]
    fn a_package_without_a_test_script_has_no_tests() {
        let t = workspace();
        let items = Npm::new(t.path()).test(&["npm:cli".into()]).unwrap();
        assert!(items.is_empty(), "{items:?}");
    }

    #[test]
    fn builds_run_the_build_script() {
        let t = workspace();
        let npm = Npm::new(t.path());
        let items = npm
            .build(&["npm:@x/a".into(), "npm:@x/b".into(), "npm:cli".into()])
            .unwrap();
        let got: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
        assert_eq!(
            got,
            [
                ("npm:@x/a", ItemOutcome::Pass),
                ("npm:@x/b", ItemOutcome::Fail),
                ("npm:cli", ItemOutcome::Skipped),
            ]
        );
    }

    #[test]
    fn an_unknown_package_is_a_tool_error() {
        let t = workspace();
        assert!(Npm::new(t.path()).test(&["npm:ghost".into()]).is_err());
        assert!(Npm::new(t.path()).test(&["cargo:core".into()]).is_err());
    }
}
