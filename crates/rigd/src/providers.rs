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
    if preferred != Path::new(name) || available_in(name, None, path) {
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
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn available_in(name: &str, home: Option<&Path>, path: Option<&OsStr>) -> bool {
    let preferred = preferred_in(name, home);
    if preferred != Path::new(name) {
        // A present local file takes precedence during launch, even when it
        // has invalid permissions; do not report an unreachable PATH fallback.
        return executable(&preferred);
    }
    let Some(path) = path else { return false };
    // Command::new("codex") on Windows does not search PATHEXT: only .exe
    // may be omitted. npm .cmd shims need an explicit, safely quoted launcher;
    // never report them as usable while our launchers do not support that.
    #[cfg(windows)]
    let filename = format!("{name}.exe");
    #[cfg(not(windows))]
    let filename = name.to_owned();
    std::env::split_paths(path).any(|dir| executable(&dir.join(&filename)))
}

pub(crate) fn detect() -> ProviderDetectResult {
    let home = std::env::var_os("HOME");
    let home = home.as_deref().map(Path::new);
    let path = std::env::var_os("PATH");
    let available = |name: &str| {
        let chosen = preferred_program(name);
        // The terminal-agent API currently accepts a String and falls back to
        // the bare Claude command for a non-UTF-8 home path.
        if name == "claude" && chosen.to_str().is_none() {
            return available_in(name, None, path.as_deref());
        }
        if chosen == Path::new(name) {
            available_in(name, home, path.as_deref())
        } else {
            executable(&chosen)
        }
    };
    ProviderDetectResult {
        codex: available("codex"),
        claude: available("claude"),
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
        assert!(!available_in("claude", None, Some(&path)));
        #[cfg(windows)]
        {
            std::fs::write(bin.join("claude.cmd"), b"fixture").unwrap();
            assert!(!available_in("claude", None, Some(&path)));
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
        assert!(available_in("claude", None, Some(&path)));
    }

    #[cfg(unix)]
    fn make_file(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, b"fixture").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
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
        assert!(!available_in("codex", Some(&home), Some(&path)));
        std::fs::create_dir(bin.join("codex")).unwrap();
        assert!(!available_in("codex", Some(&home), Some(&path)));
        std::fs::remove_dir(bin.join("codex")).unwrap();
        make_file(&bin.join("codex"), 0o755);
        assert!(available_in("codex", Some(&home), Some(&path)));
        assert!(!available_in("claude", Some(&home), Some(&path)));
        make_file(&local.join("codex"), 0o644);
        assert!(!available_in("codex", Some(&home), Some(&path)));
        make_file(&local.join("codex"), 0o755);
        assert!(available_in("codex", Some(&home), None));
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
