//! The Python adapter: every `pyproject.toml` project in the repo, built and
//! tested the way a Python project is, with no npm in between.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use plumb_protocol::{
    protocol::{ItemOutcome, RunItem},
    tool::{ToolError, ToolResult},
};

use crate::{BuildAdapter, Target, TargetKind};

const NI: ToolError = ToolError::NotImplemented("python adapter");

#[derive(Debug, Clone)]
pub struct Python {
    root: PathBuf,
}

impl Python {
    pub fn new(root: impl Into<PathBuf>) -> Python {
        Python { root: root.into() }
    }

    pub fn has_projects(&self) -> bool {
        false
    }

    pub fn project_dir(&self, _name: &str) -> ToolResult<Option<PathBuf>> {
        Err(NI)
    }

    fn projects(&self) -> ToolResult<Vec<Project>> {
        let _ = &self.root;
        Err(NI)
    }
}

struct Project;

impl BuildAdapter for Python {
    fn name(&self) -> &str {
        "python"
    }
    fn targets(&self) -> ToolResult<Vec<Target>> {
        Err(NI)
    }
    fn build(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        Err(NI)
    }
    fn test(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        Err(NI)
    }
    fn check(&self) -> ToolResult<Vec<RunItem>> {
        Err(NI)
    }
}

fn install_args(_: &[Project], _: &Project) -> (Vec<OsString>, Vec<PathBuf>) {
    (Vec::new(), Vec::new())
}

fn find<'a>(_: &'a [Project], _: &str) -> ToolResult<&'a Project> {
    Err(NI)
}

pub fn requirement_name(_: &str) -> Option<String> {
    None
}

pub fn normalize(name: &str) -> String {
    name.to_string()
}

#[allow(dead_code)]
fn unused(_: &Path, _: ItemOutcome, _: TargetKind) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(root: &Path, p: &str, c: &str) {
        let p = root.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, c).unwrap();
    }

    fn rel(root: &Path, p: &Path) -> String {
        p.strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/")
    }

    fn sorted_targets(root: &Path) -> Vec<Target> {
        let mut t = Python::new(root).targets().unwrap();
        t.sort_by(|a, b| a.id.cmp(&b.id));
        t
    }

    /// `core` (a package), `Web_App` (an application) requiring `core` in
    /// a test extra and `Helpers` in a dependency group, `helpers` with a
    /// console script, and a pyproject.toml that only configures tools.
    fn repo() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(
            r,
            "libs/core/pyproject.toml",
            "[build-system]\nrequires = [\"hatchling\"]\nbuild-backend = \"hatchling.build\"\n\n\
             [project]\nname = \"core\"\nversion = \"0.1.0\"\n",
        );
        write(r, "libs/core/src/core/__init__.py", "");
        write(r, "libs/core/src/core/__pycache__/x.pyc", "junk");
        write(r, "libs/core/src/core.egg-info/PKG-INFO", "junk");
        write(r, "libs/core/.venv/pyvenv.cfg", "");
        write(r, "libs/core/.venv/lib/site.py", "");
        write(r, "libs/core/env/pyvenv.cfg", "");
        write(r, "libs/core/build/lib/core.py", "");
        write(r, "libs/core/src/core/build/steps.py", "");
        write(r, "libs/core/tests/test_core.py", "");
        write(
            r,
            "libs/core/nested/pyproject.toml",
            "[project]\nname = \"nested\"\n",
        );
        write(
            r,
            "services/web/pyproject.toml",
            "[project]\nname = \"Web_App\"\ndependencies = [\"aiohttp>=3\"]\n\n\
             [project.optional-dependencies]\ntest = [\"core[extra] ; python_version >= '3.10'\"]\n\n\
             [dependency-groups]\ndev = [\"helpers>=1\"]\n",
        );
        write(r, "services/web/app.py", "");
        write(
            r,
            "tools/helpers/pyproject.toml",
            "[project]\nname = \"helpers\"\n[project.scripts]\nhelp = \"helpers:main\"\n",
        );
        write(
            r,
            "tools/lint/pyproject.toml",
            "[tool.ruff]\nline-length = 100\n",
        );
        write(
            r,
            "node_modules/x/pyproject.toml",
            "[project]\nname = \"ghost\"\n",
        );
        t
    }

    #[test]
    fn reads_projects_edges_and_inputs_from_every_pyproject() {
        let t = repo();
        let targets = sorted_targets(t.path());
        let ids: Vec<_> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["py:core", "py:helpers", "py:nested", "py:web-app"]);
        let (core, helpers, web) = (&targets[0], &targets[1], &targets[3]);
        assert!(core.deps.is_empty());
        assert_eq!(web.deps, ["py:core", "py:helpers"], "extra and group edges");
        assert_eq!(core.kind, TargetKind::Library);
        assert_eq!(helpers.kind, TargetKind::Binary);
        let inputs: Vec<_> = core.inputs.iter().map(|p| rel(t.path(), p)).collect();
        assert_eq!(
            inputs,
            [
                "libs/core/pyproject.toml",
                "libs/core/src/core/__init__.py",
                "libs/core/src/core/build/steps.py",
                "libs/core/tests/test_core.py",
            ]
        );
        assert!(
            core.stamps.iter().all(|s| s.starts_with("python 3.")),
            "{:?}",
            core.stamps
        );
    }

    #[test]
    fn a_project_name_finds_its_directory() {
        let t = repo();
        let py = Python::new(t.path());
        assert_eq!(
            py.project_dir("web.app").unwrap(),
            Some(t.path().join("services/web"))
        );
        assert_eq!(py.project_dir("ghost").unwrap(), None);
        assert!(py.has_projects());
        assert!(!Python::new(t.path().join("tools/lint")).has_projects());
    }

    #[test]
    fn two_projects_with_one_name_are_a_tool_error() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "a/pyproject.toml", "[project]\nname = \"x-y\"\n");
        write(t.path(), "b/pyproject.toml", "[project]\nname = \"X_Y\"\n");
        assert!(matches!(
            Python::new(t.path()).targets(),
            Err(ToolError::Internal(m)) if m.contains("two Python projects")
        ));
    }

    #[test]
    fn names_compare_as_pip_compares_them() {
        assert_eq!(normalize("Web__App.x"), "web-app-x");
        assert_eq!(
            requirement_name("aiohttp[speedups]>=3.9; python_version >= '3.10'"),
            Some("aiohttp".into())
        );
        assert_eq!(
            requirement_name("plumb_probe @ file:///x"),
            Some("plumb-probe".into())
        );
        assert_eq!(
            requirement_name(" Zope.Interface==6"),
            Some("zope-interface".into())
        );
        assert_eq!(requirement_name(">=1"), None);
    }

    #[test]
    fn an_install_brings_local_projects_editable_and_pytest_once() {
        let t = repo();
        let py = Python::new(t.path());
        let projects = py.projects().unwrap();
        let web = find(&projects, "py:web-app").unwrap();
        let (args, manifests) = install_args(&projects, web);
        let args: Vec<_> = args
            .iter()
            .map(|a| {
                a.to_string_lossy()
                    .replace(&*t.path().to_string_lossy(), "R")
            })
            .collect();
        // core is a package, installed editable; helpers is an application,
        // so only its requirements come; web is one too.
        assert_eq!(args, ["-e", "R/libs/core", "aiohttp>=3", "pytest"]);
        assert_eq!(manifests.len(), 3);
        let core = find(&projects, "py:core").unwrap();
        let (args, _) = install_args(&projects, core);
        assert_eq!(args, ["-e", ".", "pytest"]);
    }

    #[test]
    fn a_project_that_requires_pytest_gets_its_own() {
        let t = tempfile::tempdir().unwrap();
        write(
            t.path(),
            "pyproject.toml",
            "[build-system]\nrequires = [\"hatchling\"]\nbuild-backend = \"hatchling.build\"\n\
             [project]\nname = \"a\"\n[project.optional-dependencies]\ntest = [\"pytest==8.4.2\"]\n",
        );
        let py = Python::new(t.path());
        let projects = py.projects().unwrap();
        let (args, _) = install_args(&projects, &projects[0]);
        assert_eq!(args, ["-e", ".[test]"]);
    }

    /// A packaged project in src layout with pytest and unittest-style
    /// tests, requiring a local package.
    fn tested() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        let hatch =
            "[build-system]\nrequires = [\"hatchling\"]\nbuild-backend = \"hatchling.build\"\n";
        write(
            r,
            "base/pyproject.toml",
            &format!("{hatch}[project]\nname = \"base\"\nversion = \"1\"\n[tool.hatch.build.targets.wheel]\npackages = [\"src/base\"]\n"),
        );
        write(r, "base/src/base/__init__.py", "ONE = 1\n");
        write(
            r,
            "app/pyproject.toml",
            &format!("{hatch}[project]\nname = \"app\"\nversion = \"1\"\ndependencies = [\"base\"]\n[tool.hatch.build.targets.wheel]\npackages = [\"src/app\"]\n"),
        );
        write(
            r,
            "app/src/app/__init__.py",
            "from base import ONE\nTWO = ONE + 1\n",
        );
        write(
            r,
            "app/tests/test_app.py",
            "import os\nimport unittest\nimport pytest\nfrom app import TWO\n\n\
             def test_adds():\n    assert TWO == 2\n\n\
             def test_breaks():\n    assert TWO == 3\n\n\
             @pytest.mark.skip(reason='later')\ndef test_later():\n    pass\n\n\
             class Old(unittest.TestCase):\n    def test_hash(self):\n        \
             open('hash.txt', 'w').write(os.environ.get('PLUMB_DEP_HASH', 'none'))\n",
        );
        t
    }

    #[test]
    fn tests_run_with_pytest_in_the_projects_own_environment() {
        let t = tested();
        let items = Python::new(t.path()).test(&["py:app".into()]).unwrap();
        let got: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
        assert_eq!(
            got,
            [
                ("app::tests.test_app.Old.test_hash", ItemOutcome::Pass),
                ("app::tests.test_app.test_adds", ItemOutcome::Pass),
                ("app::tests.test_app.test_breaks", ItemOutcome::Fail),
                ("app::tests.test_app.test_later", ItemOutcome::Skipped),
            ]
        );
        let why = items[2].reason.as_deref().unwrap();
        assert!(why.contains("assert 2 == 3"), "{why:?}");
        assert!(t.path().join("app/.venv/pyvenv.cfg").is_file());
        assert_eq!(
            fs::read_to_string(t.path().join("app/hash.txt")).unwrap(),
            "none"
        );
    }

    #[test]
    fn a_test_sees_its_node_dependency_hash() {
        let t = tested();
        let driver = crate::driver::Driver::new(t.path()).with_adapter(Python::new(t.path()));
        let params = plumb_protocol::protocol::TestRunParams {
            selection: plumb_protocol::protocol::Selection::All,
            filter: Some("py:app".into()),
            max_bytes: None,
        };
        // The test's own output is one of the project's inputs, so read
        // the hash before it runs.
        let node = driver.graph().unwrap().node_of("py:app").unwrap().clone();
        driver.test(&params).unwrap();
        let seen = fs::read_to_string(t.path().join("app/hash.txt")).unwrap();
        assert_eq!(seen, node.hash);
    }

    #[test]
    fn an_unchanged_install_is_not_repeated_and_leaves_the_hash_alone() {
        let t = tested();
        let py = Python::new(t.path());
        let before = py.targets().unwrap();
        let items = py.build(&["py:app".into(), "py:base".into()]).unwrap();
        assert!(
            items.iter().all(|i| i.outcome == ItemOutcome::Pass),
            "{items:?}"
        );
        // The environment is not an input.
        assert_eq!(py.targets().unwrap(), before);
        let stamp = t.path().join("app/.venv/plumb-installed");
        let first = fs::metadata(&stamp).unwrap().modified().unwrap();
        py.build(&["py:app".into()]).unwrap();
        assert_eq!(fs::metadata(&stamp).unwrap().modified().unwrap(), first);
        // A changed manifest installs again.
        let manifest = t.path().join("app/pyproject.toml");
        let text = fs::read_to_string(&manifest).unwrap();
        fs::write(
            &manifest,
            text.replace("version = \"1\"", "version = \"2\""),
        )
        .unwrap();
        py.build(&["py:app".into()]).unwrap();
        assert_ne!(fs::metadata(&stamp).unwrap().modified().unwrap(), first);
    }

    #[test]
    fn a_failed_install_fails_the_build_and_the_tests() {
        let t = tempfile::tempdir().unwrap();
        write(
            t.path(),
            "pyproject.toml",
            "[project]\nname = \"a\"\ndependencies = [\"plumb-no-such-package-anywhere==0.0.0\"]\n",
        );
        let py = Python::new(t.path());
        let built = py.build(&["py:a".into()]).unwrap();
        assert_eq!(built[0].outcome, ItemOutcome::Fail);
        assert!(
            built[0].reason.as_deref().unwrap().contains("pip install"),
            "{built:?}"
        );
        let tested = py.test(&["py:a".into()]).unwrap();
        assert_eq!(tested.len(), 1);
        assert_eq!(tested[0].name, "py:a");
        assert!(tested[0]
            .reason
            .as_deref()
            .unwrap()
            .starts_with("build failed"));
    }

    #[test]
    fn checks_compile_every_project() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "a/pyproject.toml", "[project]\nname = \"a\"\n");
        write(t.path(), "a/ok.py", "x = 1\n");
        write(t.path(), "a/.venv/broken.py", "def (\n");
        write(t.path(), "b/pyproject.toml", "[project]\nname = \"b\"\n");
        write(t.path(), "b/pkg/bad.py", "def f(:\n    pass\n");
        let items = Python::new(t.path()).check().unwrap();
        let got: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
        assert_eq!(
            got,
            [
                ("check: python compileall a", ItemOutcome::Pass),
                ("check: python compileall b", ItemOutcome::Fail),
            ]
        );
        let why = items[1].reason.as_deref().unwrap();
        assert!(why.contains("SyntaxError"), "{why:?}");
    }

    #[test]
    fn an_unknown_project_is_a_tool_error() {
        let t = repo();
        let py = Python::new(t.path());
        assert!(py.test(&["py:ghost".into()]).is_err());
        assert!(py.build(&["npm:core".into()]).is_err());
    }
}
