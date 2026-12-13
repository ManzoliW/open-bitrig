//! Diagnostics from a result bundle: `xcrun xcresulttool get build-results`
//! (Xcode 16 and later) prints JSON with `errors` and `warnings`, each with
//! a message, a category and usually a `sourceURL` such as
//! `file:///path/View.swift#StartingLineNumber=11&StartingColumnNumber=4&...`
//! whose numbers count from 0.
//!
//! Parsing is lenient: Apple changes this format now and then, so missing
//! fields leave gaps instead of failing the build report.

use std::path::Path;

use rig_proto::methods::{Diagnostic, Severity};
use serde::Deserialize;

use crate::AppleError;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Results {
    status: Option<String>,
    #[serde(default)]
    errors: Vec<Issue>,
    #[serde(default)]
    warnings: Vec<Issue>,
    #[serde(default)]
    analyzer_warnings: Vec<Issue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Issue {
    #[serde(default)]
    message: String,
    issue_type: Option<String>,
    #[serde(rename = "sourceURL")]
    source_url: Option<String>,
}

/// What the result bundle says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildResults {
    /// `succeeded`, `failed`...
    pub status: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Reads `xcresulttool get build-results` JSON. Paths inside `root` become
/// relative to it.
pub fn parse_build_results(text: &str, root: &Path) -> Result<BuildResults, AppleError> {
    let results: Results = serde_json::from_str(text).map_err(|e| AppleError::Parse {
        tool: "xcresulttool",
        message: e.to_string(),
    })?;
    let roots = root_forms(root);
    let issues = results
        .errors
        .into_iter()
        .map(|i| (Severity::Error, i))
        .chain(
            results
                .warnings
                .into_iter()
                .chain(results.analyzer_warnings)
                .map(|i| (Severity::Warning, i)),
        );
    let diagnostics = issues
        .map(|(severity, issue)| {
            let location = issue
                .source_url
                .as_deref()
                .map(|url| locate(url, &roots))
                .unwrap_or_default();
            Diagnostic {
                severity,
                message: issue.message,
                file: location.file,
                path: None,
                line: location.line,
                column: location.column,
                category: issue.issue_type,
            }
        })
        .collect();
    Ok(BuildResults {
        status: results.status,
        diagnostics,
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Location {
    file: Option<String>,
    line: Option<u32>,
    column: Option<u32>,
}

/// The ways the root may be spelled in a URL: as given and resolved, with
/// `/` separators, without macOS's `/private` prefix.
fn root_forms(root: &Path) -> Vec<String> {
    let mut forms = vec![normalize(&root.to_string_lossy())];
    if let Ok(real) = std::fs::canonicalize(root) {
        let real = normalize(&real.to_string_lossy());
        if !forms.contains(&real) {
            forms.push(real);
        }
    }
    forms
}

/// `/` separators, no trailing `/`, no Windows `\\?\` prefix, and macOS's
/// `/private/tmp` and `/private/var` written as `/tmp` and `/var`.
fn normalize(path: &str) -> String {
    let mut path = path.replace('\\', "/");
    if let Some(rest) = path.strip_prefix("//?/") {
        path = rest.to_owned();
    }
    for alias in ["/private/tmp/", "/private/var/"] {
        if path.starts_with(alias) {
            path.replace_range(.."/private".len(), "");
        }
    }
    path.trim_end_matches('/').to_owned()
}

fn locate(url: &str, roots: &[String]) -> Location {
    let (path, fragment) = url.split_once('#').unwrap_or((url, ""));
    let path = percent_decode(path.strip_prefix("file://").unwrap_or(path));
    // `file:///C:/x` on Windows.
    let path = match path.as_bytes() {
        [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => path[1..].to_owned(),
        _ => path,
    };
    let number = |key: &str| {
        fragment
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(k, _)| *k == key)
            .and_then(|(_, v)| v.parse::<u32>().ok())
            .map(|n| n + 1)
    };
    let normalized = normalize(&path);
    let file = roots
        .iter()
        .find_map(|root| {
            normalized
                .strip_prefix(root.as_str())
                .and_then(|rest| rest.strip_prefix('/'))
                .filter(|rest| !rest.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or(path);
    Location {
        file: (!file.is_empty()).then_some(file),
        line: number("StartingLineNumber"),
        column: number("StartingColumnNumber"),
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(Some(hi)), Some(Some(lo))) = (
                bytes.get(i + 1).map(|b| hex(*b)),
                bytes.get(i + 2).map(|b| hex(*b)),
            )
        {
            out.push(u8::try_from(hi * 16 + lo).unwrap_or(b'?'));
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Errors `xcodebuild` itself prints before any result bundle exists, such
/// as a scheme or destination it cannot find.
pub fn tool_error(line: &str) -> Option<Diagnostic> {
    let message = line.trim().strip_prefix("xcodebuild: error: ")?;
    Some(Diagnostic {
        severity: Severity::Error,
        message: message.to_owned(),
        file: None,
        path: None,
        line: None,
        column: None,
        category: Some("xcodebuild".to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "/Users/dev/.rig/sync/PC/HelloRig-1a2b3c4d/tree";

    #[test]
    fn error_maps_to_the_project_file_and_counts_from_one() {
        let text = include_str!("../fixtures/build-results-error.json");
        let results = parse_build_results(text, Path::new(ROOT)).unwrap();
        assert_eq!(results.status.as_deref(), Some("failed"));
        assert_eq!(
            results.diagnostics,
            [Diagnostic {
                severity: Severity::Error,
                message: "Cannot find 'missingName' in scope".into(),
                file: Some("HelloRig/ContentView.swift".into()),
                path: None,
                // xcodebuild's own log says ContentView.swift:9:34.
                line: Some(9),
                column: Some(34),
                category: Some("Swift Compiler Error".into()),
            }]
        );
    }

    #[test]
    fn warnings_are_kept() {
        let text = include_str!("../fixtures/build-results-warning.json");
        let results = parse_build_results(text, Path::new(ROOT)).unwrap();
        assert_eq!(results.status.as_deref(), Some("succeeded"));
        let [warning] = results.diagnostics.as_slice() else {
            panic!("{:?}", results.diagnostics)
        };
        assert_eq!(warning.severity, Severity::Warning);
        assert_eq!(warning.file.as_deref(), Some("HelloRig/ContentView.swift"));
        assert_eq!((warning.line, warning.column), (Some(8), Some(17)));
    }

    #[test]
    fn success_has_nothing() {
        let text = include_str!("../fixtures/build-results-ok.json");
        let results = parse_build_results(text, Path::new("/anywhere")).unwrap();
        assert_eq!(results.status.as_deref(), Some("succeeded"));
        assert!(results.diagnostics.is_empty());
    }

    #[test]
    fn lenient_about_missing_fields() {
        let text = r#"{"errors": [{"message": "Signing requires a development team"}]}"#;
        let results = parse_build_results(text, Path::new(ROOT)).unwrap();
        assert_eq!(results.status, None);
        assert_eq!(results.diagnostics[0].file, None);
        assert_eq!(results.diagnostics[0].line, None);
        assert!(parse_build_results("not json", Path::new(ROOT)).is_err());
    }

    #[test]
    fn locations() {
        let roots = vec![normalize("/private/tmp/rig/tree")];
        // macOS reports /tmp for /private/tmp; spaces arrive encoded.
        let at = locate(
            "file:///tmp/rig/tree/My%20App/View.swift#StartingLineNumber=0&StartingColumnNumber=2",
            &roots,
        );
        assert_eq!(at.file.as_deref(), Some("My App/View.swift"));
        assert_eq!((at.line, at.column), (Some(1), Some(3)));
        // Outside the project: the node's path stays.
        let sdk = locate("file:///Applications/Xcode.app/x.h", &roots);
        assert_eq!(sdk.file.as_deref(), Some("/Applications/Xcode.app/x.h"));
        assert_eq!(sdk.line, None);
        // A Windows root, as a replayed build on Windows writes it.
        let win = locate(
            "file:///C:/Users/me/tree/Sources/A.swift#StartingLineNumber=4",
            &[normalize(r"C:\Users\me\tree\")],
        );
        assert_eq!(win.file.as_deref(), Some("Sources/A.swift"));
        assert_eq!(win.line, Some(5));
        // Not inside a sibling folder that shares the prefix.
        let sibling = locate("file:///tmp/rig/tree2/A.swift", &roots);
        assert_eq!(sibling.file.as_deref(), Some("/tmp/rig/tree2/A.swift"));
    }

    #[test]
    fn xcodebuild_errors() {
        let d = tool_error("xcodebuild: error: Unable to find a destination matching").unwrap();
        assert_eq!(d.message, "Unable to find a destination matching");
        assert!(tool_error("note: something").is_none());
    }
}
