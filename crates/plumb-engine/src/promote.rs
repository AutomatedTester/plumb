//! Where `session.promote` writes a session's test (spec/agents.md,
//! "Promotion"): a path inside the repository, the test's name as the
//! build driver will give it, and how it imports the client.

use std::path::{Component, Path, PathBuf};

use plumb_build::npm::Npm;
use plumb_daemon::engine::{EngineResult, PromoteTarget, Session};
use plumb_protocol::{
    protocol::{Error, ErrorKind, Method, NextCall, SessionPromoteParams},
    tool::ToolError,
};
use serde_json::json;

/// Where the client lives in the Plumb repository itself; a promoted
/// test there imports it by path, since the package is not installed.
const CLIENT_IN_REPO: &str = "client/ts/src/index.ts";

/// The package name a promoted test elsewhere imports the client from.
const CLIENT_PACKAGE: &str = "@plumb/client";

/// Works out where `params` puts the session's test, in the repository at
/// `root`.
pub(crate) fn target(
    root: &Path,
    session: &Session,
    params: &SessionPromoteParams,
) -> EngineResult<PromoteTarget> {
    let path = match &params.path {
        Some(path) => inside(path)?,
        None => beside_package(root, session, params)?,
    };
    let dir = path.parent().unwrap_or(Path::new(""));
    let test = match package_of(root, dir) {
        Some(package) => format!("{package}::{}", params.name),
        None => params.name.clone(),
    };
    let client = if root.join(CLIENT_IN_REPO).is_file() {
        let up = "../".repeat(dir.components().count());
        format!("{up}{CLIENT_IN_REPO}")
    } else {
        CLIENT_PACKAGE.to_owned()
    };
    Ok(PromoteTarget {
        path: slashed(&path),
        test,
        client,
    })
}

/// Writes `code` at the target's path under `root`, making its directory.
pub(crate) fn write(root: &Path, target: &PromoteTarget, code: &str) -> EngineResult<()> {
    let path = root.join(inside(&target.path)?);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| ToolError::Internal(format!("cannot make {}: {e}", dir.display())))?;
    }
    std::fs::write(&path, code)
        .map_err(|e| ToolError::Internal(format!("cannot write {}: {e}", path.display())).into())
}

/// `path` as a relative path that stays inside the repository, or
/// `invalid_params`.
fn inside(path: &str) -> EngineResult<PathBuf> {
    let p = Path::new(path);
    let ok = !path.is_empty()
        && p.components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    if !ok {
        return Err(Error::new(
            ErrorKind::InvalidParams,
            format!(
                "the path {path:?} leaves the repository: give one relative to plumb.toml, \
                 without `..`"
            ),
        ));
    }
    Ok(p.components().collect())
}

/// `<package dir>/promoted/<name>.test.ts`, for the package the session's
/// test is in.
fn beside_package(
    root: &Path,
    session: &Session,
    params: &SessionPromoteParams,
) -> EngineResult<PathBuf> {
    let file = format!("{}.test.ts", plumb_world::tape::file_name(&params.name));
    let package = session
        .test
        .as_deref()
        .and_then(|t| t.split_once("::"))
        .map(|(package, _)| package);
    let dir = match package {
        Some(package) if root.join("package.json").is_file() => {
            Npm::new(root).package_dir(package).ok().flatten()
        }
        _ => None,
    };
    match dir {
        Some(dir) => {
            let dir = dir.strip_prefix(root).unwrap_or(&dir).to_path_buf();
            Ok(dir.join("promoted").join(file))
        }
        None => Err(Error::new(
            ErrorKind::InvalidParams,
            match &session.test {
                Some(test) => format!(
                    "the session's test {test:?} names no npm package here, so the promoted \
                     test has no package to go beside: give a path"
                ),
                None => "the session named no test, so the promoted test has no package to go \
                         beside: give a path"
                    .to_owned(),
            },
        )
        .with_next(vec![NextCall {
            method: Method::SessionPromote,
            params: Some(json!({
                "session": params.session,
                "name": params.name,
                "language": params.language,
                "path": format!("promoted/{file}"),
            })),
            why: Some("say where the test goes, relative to plumb.toml".into()),
        }])),
    }
}

/// The name in the nearest `package.json` at or above `dir`, up to the
/// repository root.
fn package_of(root: &Path, dir: &Path) -> Option<String> {
    let mut dir = Some(dir);
    while let Some(d) = dir {
        if let Ok(text) = std::fs::read_to_string(root.join(d).join("package.json")) {
            return serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v["name"].as_str().map(str::to_owned));
        }
        dir = d.parent();
    }
    None
}

fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
