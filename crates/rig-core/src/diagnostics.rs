//! Diagnostics as text, the way compilers print them: shared by `rig build`
//! and the MCP tools.

use std::path::Path;

use rig_proto::methods::{Diagnostic, Severity};

/// `path:line:col: error: message`, the form editors and terminals link.
/// The path is relative to `cwd` when the file is under it.
pub fn format_diagnostic(d: &Diagnostic, cwd: Option<&Path>) -> String {
    let file = match (&d.path, cwd) {
        (Some(path), Some(cwd)) => relative(Path::new(path), cwd).unwrap_or_else(|| path.clone()),
        (Some(path), None) => path.clone(),
        (None, _) => d.file.clone().unwrap_or_default(),
    };
    let mut location = file;
    for n in [d.line, d.column].into_iter().flatten() {
        location.push_str(&format!(":{n}"));
    }
    let severity = match d.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
    };
    if location.is_empty() {
        format!("{severity}: {}", d.message)
    } else {
        format!("{location}: {severity}: {}", d.message)
    }
}

/// `path` under `cwd`, also when one of them went through a link (on
/// macOS, `/var` is `/private/var`).
pub(crate) fn relative(path: &Path, cwd: &Path) -> Option<String> {
    let under = |cwd: &Path| {
        path.strip_prefix(cwd)
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    };
    under(cwd).or_else(|| under(&cwd.canonicalize().ok()?))
}

/// `1 error`, `3 warnings`.
pub fn count(n: u32, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnostic(path: Option<&Path>) -> Diagnostic {
        Diagnostic {
            severity: Severity::Error,
            message: "cannot find 'titel' in scope".into(),
            file: Some("Sources/App/View.swift".into()),
            path: path.map(|p| p.to_string_lossy().into_owned()),
            line: Some(12),
            column: Some(5),
            category: None,
        }
    }

    #[test]
    fn diagnostics_read_like_compiler_output() {
        let root = std::env::temp_dir().join("app");
        let file = root.join("Sources").join("App").join("View.swift");
        let d = diagnostic(Some(&file));
        let rel = Path::new("Sources").join("App").join("View.swift");
        assert_eq!(
            format_diagnostic(&d, Some(&root)),
            format!(
                "{}:12:5: error: cannot find 'titel' in scope",
                rel.display()
            )
        );
        assert_eq!(
            format_diagnostic(&diagnostic(None), None),
            "Sources/App/View.swift:12:5: error: cannot find 'titel' in scope"
        );
        let bare = Diagnostic {
            file: None,
            line: None,
            column: None,
            severity: Severity::Warning,
            ..diagnostic(None)
        };
        assert_eq!(
            format_diagnostic(&bare, None),
            "warning: cannot find 'titel' in scope"
        );
    }
}
