//! Where a test's tape lives: `<package>/<tapes.dir>/<suite>/<test>.json`
//! (spec/world.md, "Tapes").

use std::path::{Component, Path, PathBuf};

use base64::Engine as _;
use plumb_protocol::world::{BodyEncoding, Tape, TapeEntry, TapeStatus};

use crate::WorldError;

/// The tapes directory when `[world]` names none.
pub const DEFAULT_TAPES_DIR: &str = "tapes";

/// The path of a test's tape. `package` is the directory of the package
/// that owns the test (such as `e2e`), `tapes_dir` is `tapes.dir` (`tapes`
/// when `None`), `suite` the suite file's path within the package (such as
/// `suite/runs.test.ts`) and `test` the test's name.
pub fn tape_path(
    package: &Path,
    tapes_dir: Option<&str>,
    suite: &str,
    test: &str,
) -> Result<PathBuf, WorldError> {
    let dir = tapes_dir.unwrap_or(DEFAULT_TAPES_DIR);
    let inside = |p: &str| {
        Path::new(p)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    };
    if !inside(dir) || !inside(suite) {
        return Err(WorldError::BadTapePath(format!("{dir}/{suite}")));
    }
    let suite = Path::new(suite).with_extension("");
    Ok(package
        .join(tapes_dir.unwrap_or(DEFAULT_TAPES_DIR))
        .join(suite)
        .join(format!("{}.json", file_name(test))))
}

/// The path of the tape of a test whose name does not say which suite
/// file it is in, such as `@plumb/e2e::runs > lists them`:
/// `<package>/<tapes.dir>/<test>.json`, where `<test>` is the part of the
/// name after the first `::` (spec/world.md, "Tapes"). The test of a
/// component, `component:<name>::...`, keeps its whole name, since a package
/// can have several components; but the tape a snapshot is built from is one
/// for the package, whichever of its tests builds it.
pub fn tape_path_by_name(
    package: &Path,
    tapes_dir: Option<&str>,
    test: &str,
) -> Result<PathBuf, WorldError> {
    let dir = tapes_dir.unwrap_or(DEFAULT_TAPES_DIR);
    if !Path::new(dir)
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(WorldError::BadTapePath(dir.to_owned()));
    }
    // Package names hold no ':', so the first `::` ends the package.
    let test = match test.split_once("::") {
        Some((of, title)) if !of.starts_with("component:") || title.starts_with("snapshot ") => {
            title
        }
        _ => test,
    };
    Ok(package.join(dir).join(format!("{}.json", file_name(test))))
}

/// A test name as a file name: each character outside `A-Za-z0-9._-`
/// becomes `-`.
pub fn file_name(test: &str) -> String {
    test.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// How a tape writes the app's origin (spec/world.md, "Tapes").
pub const APP: &str = "{app}";

/// The origin of the URL an app is opened at, as the browser writes it:
/// `None` for a URL with no network origin, such as `about:blank`.
pub fn app_origin(url: &str) -> Option<String> {
    if !(url.contains("://")) {
        return None;
    }
    crate::drift::origin(url)
}

/// `url` as a tape writes it: the app's origin becomes [`APP`].
pub fn to_taped(url: &str, app: Option<&str>) -> String {
    match app.and_then(|app| url.strip_prefix(app)) {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '?', '#']) => {
            format!("{APP}{rest}")
        }
        _ => url.to_owned(),
    }
}

/// A taped URL as the current session sends it: [`APP`] becomes the
/// app's origin, once the app is open.
pub fn from_taped(url: &str, app: Option<&str>) -> String {
    match (url.strip_prefix(APP), app) {
        (Some(rest), Some(app)) => format!("{app}{rest}"),
        _ => url.to_owned(),
    }
}

/// Whether a taped URL is the app's own.
pub fn is_app_url(url: &str) -> bool {
    url.starts_with(APP)
}

/// Checks that no two tests of a suite record to the same tape. `tests`
/// are the suite's test names; the error names the first clash.
pub fn check_unique<'a>(tests: impl IntoIterator<Item = &'a str>) -> Result<(), WorldError> {
    let mut seen: std::collections::HashMap<String, &str> = Default::default();
    for test in tests {
        // Lower case, since macOS and Windows file systems ignore case.
        let path = format!("{}.json", file_name(test).to_ascii_lowercase());
        if let Some(first) = seen.get(&path) {
            return Err(WorldError::TapeClash {
                first: (*first).to_owned(),
                second: test.to_owned(),
                path,
            });
        }
        seen.insert(path, test);
    }
    Ok(())
}

/// Reads a tape. `Ok(None)` when there is no file: the test has no tape.
/// A file that is not a tape is a tool error naming it.
pub fn read(path: &Path) -> Result<Option<Tape>, WorldError> {
    let bad = |why: String| WorldError::BadTape {
        path: path.display().to_string(),
        why,
    };
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(bad(e.to_string())),
    };
    // The version first: a later version may have fields this one lacks.
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| bad(e.to_string()))?;
    match value.get("version").and_then(serde_json::Value::as_u64) {
        Some(1) => {}
        Some(v) => return Err(bad(format!("version {v}, and Plumb reads version 1"))),
        None => return Err(bad("no version".into())),
    }
    serde_json::from_value::<Tape>(value)
        .map(Some)
        .map_err(|e| bad(e.to_string()))
}

/// Marks each entry recorded now as accepted that a person accepted before:
/// the same answer to the same request, from the same code. An answer's
/// `date` says only when it was recorded.
pub fn keep_accepted(before: &Tape, now: &mut [TapeEntry]) {
    let answer = |entry: &TapeEntry| {
        let mut response = entry.response.clone();
        if let Some(headers) = &mut response.headers {
            headers.remove("date");
        }
        (entry.request.clone(), response)
    };
    let mut accepted: Vec<_> = before
        .entries
        .iter()
        .filter_map(|e| Some((e.provenance.as_ref()?, answer(e))))
        .filter(|(p, _)| p.status == TapeStatus::Accepted)
        .collect();
    for entry in now {
        let given = answer(entry);
        let Some(provenance) = &mut entry.provenance else {
            continue;
        };
        let same = accepted.iter().position(|(p, before)| {
            (&p.service, &p.code) == (&provenance.service, &provenance.code) && *before == given
        });
        if let Some(at) = same {
            let (by, _) = accepted.swap_remove(at);
            provenance.status = TapeStatus::Accepted;
            provenance.accepted_by = by.accepted_by.clone();
        }
    }
}

/// The entries of `tape` a service gave that nobody has accepted yet.
pub fn provisional(tape: &Tape) -> impl Iterator<Item = usize> + '_ {
    let entries = tape.entries.iter().enumerate();
    entries
        .filter(|(_, e)| {
            let status = e.provenance.as_ref().map(|p| p.status);
            status == Some(TapeStatus::Provisional)
        })
        .map(|(at, _)| at)
}

/// The bytes of a body on a tape, or why it has none.
pub fn body(body: Option<&str>, encoding: Option<BodyEncoding>) -> Result<Vec<u8>, String> {
    let body = body.unwrap_or_default();
    match encoding {
        Some(BodyEncoding::Base64) => base64::engine::general_purpose::STANDARD
            .decode(body)
            .map_err(|e| format!("the tape's body is not base64: {e}")),
        _ => Ok(body.as_bytes().to_vec()),
    }
}

/// Writes a tape, creating its directories. The JSON is pretty-printed
/// with a final newline, so a re-recorded tape diffs line by line.
pub fn write(path: &Path, tape: &Tape) -> Result<(), WorldError> {
    let bad = |why: String| WorldError::BadTape {
        path: path.display().to_string(),
        why,
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| bad(e.to_string()))?;
    }
    let mut text = serde_json::to_string_pretty(tape).map_err(|e| bad(e.to_string()))?;
    text.push('\n');
    // Written beside it, then renamed over it: a run stopped half way never
    // leaves half a tape.
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| bad(e.to_string()))?;
    std::io::Write::write_all(&mut file, text.as_bytes()).map_err(|e| bad(e.to_string()))?;
    file.persist(path).map_err(|e| bad(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_components_tape_names_it_and_a_snapshots_is_its_packages() {
        let name = |test: &str| {
            let path = tape_path_by_name(Path::new("web"), None, test).unwrap();
            path.to_string_lossy().replace('\\', "/")
        };
        let badge = "component:badge::shows a::b";
        assert_eq!(name(badge), "web/tapes/component-badge--shows-a--b.json");
        assert_eq!(name("@x/web::shows a::b"), "web/tapes/shows-a--b.json");
        for of in ["@x/web", "component:badge", "component:card"] {
            let test = format!("{of}::snapshot signed-in");
            assert_eq!(name(&test), "web/tapes/snapshot-signed-in.json");
        }
    }

    use std::collections::BTreeMap;

    use plumb_protocol::world::{HeaderValue, TapeProvenance, TapeRequest, TapeResponse};

    fn tape() -> Tape {
        Tape {
            version: 1,
            test: "npm:@plumb/e2e::lists runs".into(),
            recorded_at: "2026-12-20T15:00:00Z".into(),
            entries: vec![TapeEntry {
                request: TapeRequest {
                    method: "GET".into(),
                    url: "http://127.0.0.1:7778/timelines/index.json".into(),
                    headers: None,
                    body: None,
                    encoding: None,
                },
                response: TapeResponse {
                    status: 200,
                    headers: None,
                    body: Some("{\"runs\":[]}".into()),
                    encoding: None,
                },
                provenance: None,
            }],
        }
    }

    #[test]
    fn what_was_accepted_is_the_same_answer_of_the_same_code() {
        let entry = |service: &str, code: &str, date: &str| {
            let mut entry = tape().entries.remove(0);
            entry.response.headers = Some(BTreeMap::from([(
                "date".into(),
                HeaderValue::One(date.into()),
            )]));
            entry.provenance = Some(TapeProvenance {
                service: service.into(),
                code: code.into(),
                status: TapeStatus::Provisional,
                accepted_by: None,
            });
            entry
        };
        let mut before = tape();
        before.entries = vec![entry("cart", "a", "then")];
        let by = before.entries[0].provenance.as_mut().unwrap();
        by.status = TapeStatus::Accepted;
        by.accepted_by = Some("sam".into());
        let mut other = entry("cart", "a", "now");
        other.response.status = 500;
        // The last is a second one, which nobody has seen.
        let mut now = vec![
            entry("pricing", "a", "now"),
            entry("cart", "b", "now"),
            other,
            entry("cart", "a", "now"),
            entry("cart", "a", "now"),
        ];
        keep_accepted(&before, &mut now);
        let accepted = now.iter().map(|e| e.provenance.as_ref().unwrap());
        let accepted: Vec<_> = accepted.map(|p| p.accepted_by.as_deref()).collect();
        assert_eq!(accepted, [None, None, None, Some("sam"), None]);
        now[3].provenance.as_mut().unwrap().status = TapeStatus::Provisional;
        before.entries = now;
        assert_eq!(provisional(&before).collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn the_apps_origin_is_taped_as_a_placeholder() {
        let app = Some("http://127.0.0.1:41733");
        assert_eq!(
            to_taped("http://127.0.0.1:41733/runs?x=1", app),
            "{app}/runs?x=1"
        );
        assert_eq!(to_taped("http://127.0.0.1:41733", app), "{app}");
        // Another port, another origin, or no app yet: as it is.
        assert_eq!(
            to_taped("http://127.0.0.1:417331/runs", app),
            "http://127.0.0.1:417331/runs"
        );
        assert_eq!(
            to_taped("https://api.test/runs", app),
            "https://api.test/runs"
        );
        assert_eq!(
            to_taped("http://127.0.0.1:41733/runs", None),
            "http://127.0.0.1:41733/runs"
        );
        assert_eq!(
            from_taped("{app}/runs", Some("http://127.0.0.1:5")),
            "http://127.0.0.1:5/runs"
        );
        assert_eq!(from_taped("{app}/runs", None), "{app}/runs");
        assert!(is_app_url("{app}/runs"));
        assert!(!is_app_url("https://api.test/{app}"));
    }

    #[test]
    fn an_apps_origin_comes_from_the_url_it_opens() {
        assert_eq!(
            app_origin("http://127.0.0.1:41733/#/runs").as_deref(),
            Some("http://127.0.0.1:41733")
        );
        assert_eq!(
            app_origin("HTTPS://App.Test:443/x?y").as_deref(),
            Some("https://app.test")
        );
        assert_eq!(app_origin("about:blank"), None);
    }

    #[test]
    fn a_test_whose_name_has_no_suite_file_keeps_its_tape_in_the_tapes_dir() {
        assert_eq!(
            tape_path_by_name(Path::new("e2e"), None, "@plumb/e2e::runs > lists them").unwrap(),
            Path::new("e2e/tapes/runs---lists-them.json")
        );
        assert_eq!(
            tape_path_by_name(Path::new("e2e"), Some("rec"), "lists").unwrap(),
            Path::new("e2e/rec/lists.json")
        );
        assert_eq!(
            tape_path_by_name(Path::new("e2e"), None, "@plumb/e2e::a::b > t").unwrap(),
            Path::new("e2e/tapes/a--b---t.json")
        );
        assert!(tape_path_by_name(Path::new("e2e"), Some("../x"), "t").is_err());
    }

    #[test]
    fn a_tape_round_trips_through_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tapes/suite/runs.test/lists-runs.json");
        assert_eq!(read(&path), Ok(None));
        write(&path, &tape()).unwrap();
        assert_eq!(read(&path), Ok(Some(tape())));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.ends_with("}\n"), "{text}");
        // Written whole or not at all: no temporary file is left beside it.
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("lists-runs.json")]);
        assert!(text.lines().count() > 5, "pretty-printed: {text}");
    }

    #[test]
    fn the_spec_examples_read_as_tapes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/examples/world");
        for name in ["Tape.one-exchange.json", "Tape.set-cookies.json"] {
            assert!(read(&root.join(name)).unwrap().is_some(), "{name}");
        }
    }

    #[test]
    fn a_file_that_is_not_a_tape_is_a_tool_error_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.json");
        std::fs::write(&path, "{\"version\": 1}").unwrap();
        match read(&path) {
            Err(WorldError::BadTape { path: p, .. }) => assert_eq!(p, path.display().to_string()),
            other => panic!("expected BadTape, got {other:?}"),
        }
        // A later version may add fields: the version is what to report.
        std::fs::write(
            &path,
            r#"{"version": 2, "test": "t", "recorded_at": "x", "entries": [], "more": 1}"#,
        )
        .unwrap();
        match read(&path) {
            Err(WorldError::BadTape { why, .. }) => {
                assert_eq!(why, "version 2, and Plumb reads version 1")
            }
            other => panic!("expected BadTape, got {other:?}"),
        }
    }

    #[test]
    fn a_tape_sits_beside_its_suite() {
        assert_eq!(
            tape_path(
                Path::new("e2e"),
                None,
                "suite/runs.test.ts",
                "shows two runs"
            ),
            Ok(PathBuf::from(
                "e2e/tapes/suite/runs.test/shows-two-runs.json"
            ))
        );
        assert_eq!(
            tape_path(Path::new("/r/e2e"), Some("recorded"), "net.ts", "a"),
            Ok(PathBuf::from("/r/e2e/recorded/net/a.json"))
        );
    }

    #[test]
    fn only_the_last_extension_of_the_suite_goes() {
        assert_eq!(
            tape_path(Path::new("p"), None, "a.b/c", "t"),
            Ok(PathBuf::from("p/tapes/a.b/c/t.json"))
        );
    }

    #[test]
    fn a_tape_never_leaves_its_package() {
        let bad = |dir: Option<&str>, suite: &str| {
            assert_eq!(
                tape_path(Path::new("e2e"), dir, suite, "t"),
                Err(WorldError::BadTapePath(format!(
                    "{}/{suite}",
                    dir.unwrap_or("tapes")
                ))),
                "{dir:?} {suite}"
            );
        };
        bad(None, "/abs/a.ts");
        bad(None, "../a.ts");
        bad(Some("../../etc"), "a.ts");
        bad(Some("/tmp"), "a.ts");
    }

    #[test]
    fn test_names_keep_only_safe_characters() {
        assert_eq!(
            file_name("network log: 404 (blob)"),
            "network-log--404--blob-"
        );
        assert_eq!(file_name("v1.2_ok-yes"), "v1.2_ok-yes");
        assert_eq!(file_name("café/../x"), "caf--..-x");
    }

    #[test]
    fn names_that_differ_only_in_case_clash() {
        assert_eq!(
            check_unique(["Sign in", "sign in"]),
            Err(WorldError::TapeClash {
                first: "Sign in".into(),
                second: "sign in".into(),
                path: "sign-in.json".into(),
            })
        );
    }

    #[test]
    fn two_tests_on_one_tape_are_a_tool_error() {
        assert_eq!(check_unique(["a b", "a c"]), Ok(()));
        assert_eq!(
            check_unique(["x", "a b", "a?b"]),
            Err(WorldError::TapeClash {
                first: "a b".into(),
                second: "a?b".into(),
                path: "a-b.json".into(),
            })
        );
    }
}
