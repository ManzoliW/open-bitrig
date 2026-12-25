//! Read-only provider executable discovery. No shells, subprocesses or credentials.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use rig_proto::methods::ProviderDetectResult;

/// Preserve the executables selected by Codex and Claude's current launchers:
/// prefer the native local install if present, otherwise let the OS search PATH.
pub(crate) fn preferred_program(name: &str) -> PathBuf {
    let home = std::env::var_os("HOME");
    let path = std::env::var_os("PATH");
    #[cfg(target_os = "macos")]
    let fallback = [
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    #[cfg(not(target_os = "macos"))]
    let fallback: [PathBuf; 0] = [];
    resolve_in(
        name,
        home.as_deref().map(Path::new),
        path.as_deref(),
        &fallback,
    )
}

fn preferred_in(name: &str, home: Option<&Path>) -> PathBuf {
    home.map(|home| home.join(".local").join("bin").join(name))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from(name))
}

fn resolve_in(
    name: &str,
    home: Option<&Path>,
    path: Option<&OsStr>,
    fallback: &[PathBuf],
) -> PathBuf {
    let preferred = preferred_in(name, home);
    if preferred != Path::new(name) || find_executable(name, None, path).is_some() {
        return preferred;
    }
    fallback
        .iter()
        .map(|dir| dir.join(name))
        .find(|path| executable(path))
        .unwrap_or(preferred)
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

fn find_executable(name: &str, home: Option<&Path>, path: Option<&OsStr>) -> Option<PathBuf> {
    let preferred = preferred_in(name, home);
    if preferred != Path::new(name) {
        // A present local file takes precedence during launch, even when it
        // has invalid permissions; do not report an unreachable PATH fallback.
        return executable(&preferred).then_some(preferred);
    }
    // Command::new("codex") on Windows does not search PATHEXT: only .exe
    // may be omitted. npm .cmd shims need an explicit, safely quoted launcher;
    // never report them as usable while our launchers do not support that.
    #[cfg(windows)]
    let filename = format!("{name}.exe");
    #[cfg(not(windows))]
    let filename = name.to_owned();
    std::env::split_paths(path?)
        .map(|dir| dir.join(&filename))
        .find(|candidate| executable(candidate))
}

/// Resolve the launcher's symlink only. Running `--version` would execute an
/// arbitrary program on PATH, and a surrounding folder alone is not evidence
/// of a version. Only accept numeric releases in known native install layouts.
fn version_hint(name: &str, path: &Path) -> Option<String> {
    let target = path.canonicalize().ok()?;
    let version = match name {
        "claude"
            if target
                .parent()?
                .ends_with(Path::new("share").join("claude").join("versions")) =>
        {
            target.file_name()?.to_str()?
        }
        "codex" if target.ends_with(Path::new("bin").join("codex")) => {
            let release = target.parent()?.parent()?;
            if !release
                .parent()?
                .ends_with(Path::new("packages").join("standalone").join("releases"))
            {
                return None;
            }
            let label = release.file_name()?.to_str()?;
            label
                .strip_suffix("-aarch64-apple-darwin")
                .or_else(|| label.strip_suffix("-x86_64-apple-darwin"))?
        }
        _ => return None,
    };
    let mut parts = version.split('.');
    let numeric = (0..3).all(|_| {
        parts.next().is_some_and(|part| {
            (1..=6).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit())
        })
    });
    (numeric && parts.next().is_none()).then(|| version.to_owned())
}

pub(crate) fn detect() -> ProviderDetectResult {
    let home = std::env::var_os("HOME");
    let home = home.as_deref().map(Path::new);
    let path = std::env::var_os("PATH");
    let locate = |name: &str| {
        let chosen = preferred_program(name);
        // The terminal-agent API currently accepts a String and falls back to
        // the bare Claude command for a non-UTF-8 home path.
        if name == "claude" && chosen.to_str().is_none() {
            return find_executable(name, None, path.as_deref());
        }
        if chosen == Path::new(name) {
            find_executable(name, home, path.as_deref())
        } else {
            executable(&chosen).then_some(chosen)
        }
    };
    describe(locate("codex").as_deref(), locate("claude").as_deref())
}

fn describe(codex: Option<&Path>, claude: Option<&Path>) -> ProviderDetectResult {
    ProviderDetectResult {
        codex: codex.is_some(),
        claude: claude.is_some(),
        codex_version: codex.and_then(|path| version_hint("codex", path)),
        claude_version: claude.and_then(|path| version_hint("claude", path)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_path_without_using_the_process_environment() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let path = std::env::join_paths([&bin]).unwrap();
        assert!(find_executable("claude", None, Some(&path)).is_none());
        #[cfg(windows)]
        {
            std::fs::write(bin.join("claude.cmd"), b"fixture").unwrap();
            assert!(find_executable("claude", None, Some(&path)).is_none());
        }
        #[cfg(windows)]
        let candidate = bin.join("claude.exe");
        #[cfg(not(windows))]
        let candidate = bin.join("claude");
        std::fs::write(&candidate, b"fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&candidate, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(
            find_executable("claude", None, Some(&path)),
            Some(candidate)
        );
    }

    #[cfg(unix)]
    fn make_file(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, b"fixture").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn reports_versions_only_for_known_native_installs() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let bin = home.join(".local/bin");
        let releases = home.join(".codex/packages/standalone");
        let release = releases.join("releases/0.123.0-aarch64-apple-darwin");
        let claude = home.join(".local/share/claude/versions/2.1.30");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(release.join("bin")).unwrap();
        std::fs::create_dir_all(claude.parent().unwrap()).unwrap();
        make_file(&release.join("bin/codex"), 0o755);
        make_file(&claude, 0o755);
        symlink(&release, releases.join("current")).unwrap();
        symlink(releases.join("current/bin/codex"), bin.join("codex")).unwrap();
        symlink(&claude, bin.join("claude")).unwrap();
        let result = describe(
            find_executable("codex", Some(home), None).as_deref(),
            find_executable("claude", Some(home), None).as_deref(),
        );
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            serde_json::json!({
                "codex": true, "claude": true,
                "codex_version": "0.123.0", "claude_version": "2.1.30"
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn unknown_layouts_and_untrusted_labels_never_leak_to_clients() {
        let temp = tempfile::tempdir().unwrap();
        let versions = temp.path().join("share/claude/versions");
        std::fs::create_dir_all(&versions).unwrap();
        for label in [
            "1.2",
            "1..2",
            "1.2.3.4",
            "1.2.3-extra",
            "1.2.1234567",
            "1.2.３",
        ] {
            let claude = versions.join(label);
            make_file(&claude, 0o755);
            assert_eq!(version_hint("claude", &claude), None);
        }
        let codex = temp.path().join("0.9.1-aarch64-apple-darwin/bin/codex");
        std::fs::create_dir_all(codex.parent().unwrap()).unwrap();
        make_file(&codex, 0o755);
        let legacy = serde_json::json!({"codex": true, "claude": false});
        assert_eq!(
            serde_json::to_value(describe(Some(&codex), None)).unwrap(),
            legacy
        );
        let parsed: ProviderDetectResult = serde_json::from_value(legacy).unwrap();
        assert!(parsed.codex_version.is_none() && parsed.claude_version.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn detects_executables_only_and_respects_launcher_precedence() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let local = home.join(".local/bin");
        let bin = temp.path().join("path");
        std::fs::create_dir_all(&local).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let path = std::env::join_paths([&bin]).unwrap();
        assert!(find_executable("codex", Some(&home), Some(&path)).is_none());
        std::fs::create_dir(bin.join("codex")).unwrap();
        assert!(find_executable("codex", Some(&home), Some(&path)).is_none());
        std::fs::remove_dir(bin.join("codex")).unwrap();
        make_file(&bin.join("codex"), 0o755);
        assert_eq!(
            find_executable("codex", Some(&home), Some(&path)),
            Some(bin.join("codex"))
        );
        assert!(find_executable("claude", Some(&home), Some(&path)).is_none());
        make_file(&local.join("codex"), 0o644);
        assert!(find_executable("codex", Some(&home), Some(&path)).is_none());
        make_file(&local.join("codex"), 0o755);
        assert_eq!(
            find_executable("codex", Some(&home), None),
            Some(local.join("codex"))
        );
        assert_eq!(preferred_in("codex", Some(&home)), local.join("codex"));
        let brew = temp.path().join("brew");
        std::fs::create_dir_all(&brew).unwrap();
        make_file(&brew.join("claude"), 0o755);
        assert_eq!(
            resolve_in("claude", Some(&home), None, std::slice::from_ref(&brew)),
            brew.join("claude")
        );
        make_file(&bin.join("claude"), 0o755);
        assert_eq!(
            resolve_in("claude", Some(&home), Some(&path), &[brew]),
            PathBuf::from("claude")
        );
    }
}
