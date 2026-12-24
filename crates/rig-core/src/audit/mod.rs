//! `rig audit`: known store problems in an app project, found by reading
//! its files. Works offline on any OS; runs no Xcode or Gradle.
//!
//! False positives cost more than gaps here: a value that needs a build to
//! evaluate is reported as unverified, never guessed. The checks, their ids
//! and the store rules behind them are in docs/decisions/019.

mod android;
mod gradle;
mod ios;
mod pbxproj;
mod plist;
mod source;
mod xml;

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf, Prefix};

use rig_proto::methods::{
    AuditApp, AuditFinding, AuditReport, AuditSeverity, PLATFORM_ANDROID, PLATFORM_IOS,
};

use crate::diagnostics::{count, relative};

/// Files looked at in one folder, at most.
const MAX_FILES: usize = 20_000;

#[derive(Debug, thiserror::Error)]
pub enum AuditError {
    #[error("{0} is not a folder")]
    NotAFolder(String),
    #[error("no Xcode project (.xcodeproj) or Android app module (build.gradle) in {0}")]
    NoApp(String),
    #[error("nothing could be checked in {0}: {1}")]
    NothingChecked(String, String),
}

/// Checks every iOS and Android app in the folder `root`.
pub fn audit(root: &Path) -> Result<AuditReport, AuditError> {
    if !root.is_dir() {
        return Err(AuditError::NotAFolder(root.display().to_string()));
    }
    let root = normalize(root);
    let mut findings = Findings {
        root: &root,
        apps: Vec::new(),
        current: None,
        list: Vec::new(),
    };
    let mut projects = 0;
    for file in project_files(&root) {
        findings.current = None;
        let name = file.file_name().unwrap_or_default();
        if name == "project.pbxproj" {
            projects += 1;
            ios::audit(&file, &mut findings);
        } else if android::audit(&file, &mut findings) {
            projects += 1;
        }
    }
    if projects == 0 {
        return Err(AuditError::NoApp(root.display().to_string()));
    }
    // "No known problems" would be false for projects rig cannot read.
    if findings.apps.is_empty() {
        let why: Vec<String> = findings
            .list
            .iter()
            .map(|(_, f)| format!("{}: {}", f.file.as_deref().unwrap_or("?"), f.message))
            .collect();
        return Err(AuditError::NothingChecked(
            root.display().to_string(),
            why.join("; "),
        ));
    }
    Ok(findings.report())
}

/// `path:line: error: message [id]`, then the fix on its own line. Paths are
/// relative to `cwd` when under it.
pub fn format_finding(f: &AuditFinding, cwd: Option<&Path>) -> String {
    let mut out = String::new();
    if let Some(path) = &f.path {
        let shown = cwd.and_then(|cwd| relative(Path::new(path), cwd));
        out.push_str(shown.as_deref().unwrap_or(path));
        if let Some(line) = f.line {
            out.push_str(&format!(":{line}"));
        }
        out.push_str(": ");
    }
    let severity = match f.severity {
        AuditSeverity::Error => "error",
        AuditSeverity::Warning => "warning",
        AuditSeverity::Info => "info",
    };
    out.push_str(&format!(
        "{severity}: {} [{}]\n  fix: {}",
        f.message, f.id, f.fix
    ));
    out
}

/// What was checked, and the result: `Audited HelloRig (iOS): 1 error, 1
/// warning`.
pub fn headline(report: &AuditReport) -> String {
    let apps: Vec<String> = report
        .apps
        .iter()
        .map(|a| {
            let platform = if a.platform == PLATFORM_IOS {
                "iOS"
            } else {
                "Android"
            };
            format!("{} ({platform})", a.name)
        })
        .collect();
    format!("Audited {}: {}", apps.join(", "), report.summary)
}

/// Findings as they are collected, with the app each belongs to.
struct Findings<'a> {
    root: &'a Path,
    apps: Vec<AuditApp>,
    /// The app being checked; `None` for findings about a whole project.
    current: Option<usize>,
    list: Vec<(Option<usize>, AuditFinding)>,
}

/// Where a finding is: a file and maybe a line.
type Place<'a> = Option<(&'a Path, Option<u32>)>;

impl Findings<'_> {
    /// Later findings belong to this app.
    fn app(&mut self, platform: &str, name: &str) {
        self.apps.push(AuditApp {
            platform: platform.to_owned(),
            name: name.to_owned(),
        });
        self.current = Some(self.apps.len() - 1);
    }

    fn add(
        &mut self,
        severity: AuditSeverity,
        id: &str,
        message: impl Into<String>,
        fix: impl Into<String>,
        place: Place<'_>,
    ) {
        let (file, path, line) = match place {
            Some((path, line)) => (
                Some(self.shown(path)),
                Some(path.to_string_lossy().into_owned()),
                line,
            ),
            None => (None, None, None),
        };
        let finding = AuditFinding {
            id: id.to_owned(),
            severity,
            message: message.into(),
            fix: fix.into(),
            file,
            path,
            line,
        };
        self.list.push((self.current, finding));
    }

    fn error(&mut self, id: &str, message: impl Into<String>, fix: impl Into<String>, at: Place) {
        self.add(AuditSeverity::Error, id, message, fix, at);
    }

    fn warning(&mut self, id: &str, message: impl Into<String>, fix: impl Into<String>, at: Place) {
        self.add(AuditSeverity::Warning, id, message, fix, at);
    }

    fn info(&mut self, id: &str, message: impl Into<String>, fix: impl Into<String>, at: Place) {
        self.add(AuditSeverity::Info, id, message, fix, at);
    }

    /// A value that only a build can tell.
    fn unverified(&mut self, platform: &str, what: &str, why: &str, at: Place) {
        self.info(
            &format!("{platform}.unverified"),
            format!("{what} could not be verified: {why}"),
            "Check it in the built app; rig does not evaluate build variables.",
            at,
        );
    }

    /// `path` relative to the audited folder, with `/`, when it is in it.
    fn shown(&self, path: &Path) -> String {
        match path.strip_prefix(self.root) {
            Ok(inside) => inside
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/"),
            Err(_) => path.to_string_lossy().into_owned(),
        }
    }

    fn report(self) -> AuditReport {
        // Targets that share files find the same thing twice.
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut list: Vec<(Option<usize>, bool, AuditFinding)> = Vec::new();
        for (app, f) in self.list {
            let key = format!("{}\n{:?}\n{:?}\n{}", f.id, f.path, f.line, f.message);
            if let Some(&at) = seen.get(&key) {
                list[at].1 |= list[at].0 != app;
            } else {
                seen.insert(key, list.len());
                list.push((app, false, f));
            }
        }
        let mut findings: Vec<AuditFinding> = list
            .into_iter()
            .map(|(app, shared, mut f)| {
                if let Some(app) = app.filter(|_| !shared && self.apps.len() > 1) {
                    f.message = format!("{}: {}", self.apps[app].name, f.message);
                }
                f
            })
            .collect();
        findings.sort_by(|a, b| {
            (a.severity, &a.file, a.line, &a.id).cmp(&(b.severity, &b.file, b.line, &b.id))
        });
        let n = |severity| {
            let n = findings.iter().filter(|f| f.severity == severity).count();
            u32::try_from(n).unwrap_or(u32::MAX)
        };
        let (errors, warnings, infos) = (
            n(AuditSeverity::Error),
            n(AuditSeverity::Warning),
            n(AuditSeverity::Info),
        );
        let mut parts = Vec::new();
        if errors + warnings == 0 {
            parts.push("no known problems found".to_owned());
        }
        for (n, noun) in [(errors, "error"), (warnings, "warning"), (infos, "note")] {
            if n > 0 {
                parts.push(count(n, noun));
            }
        }
        AuditReport {
            root: self.root.to_string_lossy().into_owned(),
            apps: self.apps,
            findings,
            errors,
            warnings,
            infos,
            summary: parts.join(", "),
        }
    }
}

/// Bundle and application IDs from templates and tutorials.
fn is_placeholder_id(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    let mut parts = id.split('.');
    let (first, second) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    id.starts_with("org.reactjs.native.example")
        || first == "example"
        || [
            "example",
            "yourcompany",
            "yourcompanyname",
            "your-company",
            "yourdomain",
            "yourname",
            "mycompany",
            "companyname",
            "mydomain",
        ]
        .contains(&second)
}

/// `path` without `.` and `..`, by its text only: project files write
/// `../Shared/A.swift`, and paths under one folder must compare equal.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            part => out.push(part),
        }
    }
    out
}

/// The file `path` that a project file names, seen from `base`. `None` for
/// another drive or a network share: only reading `\\server\share` makes
/// Windows sign in to that server, and the project may not be trusted.
fn named_file(base: &Path, path: impl AsRef<Path>) -> Option<PathBuf> {
    fn drive(path: &Path) -> Option<Prefix<'_>> {
        match path.components().next() {
            Some(Component::Prefix(prefix)) => Some(prefix.kind()),
            _ => None,
        }
    }
    let path = normalize(&base.join(path));
    (drive(&path) == drive(base)).then_some(path)
}

/// Dependencies and build output: not this project's to fix.
fn is_skipped(dir: &Path) -> bool {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    match &*name {
        "Pods" | "Carthage" | "DerivedData" | "SourcePackages" | "node_modules" => true,
        // Gradle's and Xcode's output, but not a package named `build`.
        "build" => dir.parent().is_some_and(|parent| {
            [
                "build.gradle",
                "build.gradle.kts",
                "settings.gradle",
                "settings.gradle.kts",
            ]
            .iter()
            .any(|f| parent.join(f).is_file())
                || has_xcodeproj(parent)
        }),
        _ => dir.join("CACHEDIR.TAG").is_file(),
    }
}

fn has_xcodeproj(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            Path::new(&e.file_name())
                .extension()
                .is_some_and(|x| x == "xcodeproj")
        })
    })
}

/// Every file under `dir` in a fixed order, without hidden files, links and
/// dependencies.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let walk = ignore::WalkBuilder::new(dir)
        .standard_filters(false)
        .hidden(true)
        .follow_links(false)
        .max_depth(Some(24))
        .sort_by_file_name(Ord::cmp)
        .filter_entry(|e| {
            e.depth() == 0 || !(e.file_type().is_some_and(|t| t.is_dir()) && is_skipped(e.path()))
        })
        .build();
    walk.flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .map(ignore::DirEntry::into_path)
        .take(MAX_FILES)
        .collect()
}

/// The Xcode projects and Gradle build scripts under `root`.
fn project_files(root: &Path) -> Vec<PathBuf> {
    let walk = ignore::WalkBuilder::new(root)
        .standard_filters(false)
        .hidden(true)
        .follow_links(false)
        .max_depth(Some(10))
        .sort_by_file_name(Ord::cmp)
        .filter_entry(|e| {
            e.depth() == 0 || !(e.file_type().is_some_and(|t| t.is_dir()) && is_skipped(e.path()))
        })
        .build();
    walk.flatten()
        .filter(|e| {
            ["project.pbxproj", "build.gradle", "build.gradle.kts"]
                .iter()
                .any(|f| e.file_name() == *f)
        })
        .map(ignore::DirEntry::into_path)
        .collect()
}

#[cfg(test)]
mod tests;
