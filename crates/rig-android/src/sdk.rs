//! Finding the user's SDK and running its tools.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use crate::AndroidError;

/// How long a quick tool call (`adb devices`, `getprop`) may take.
pub(crate) const SHORT: Duration = Duration::from_secs(30);
/// How long `adb install` may take.
pub(crate) const LONG: Duration = Duration::from_secs(300);

/// `name.exe` on Windows, `name` elsewhere.
pub(crate) fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

pub(crate) fn adb_in(sdk: &Path) -> PathBuf {
    sdk.join("platform-tools").join(exe("adb"))
}

/// The folders to look in, in order.
pub(crate) fn candidates() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(v) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            dirs.push(PathBuf::from(v));
        }
    }
    dirs.extend(default_dir());
    dirs
}

fn default_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(dirs::data_local_dir)?;
        Some(local.join("Android").join("Sdk"))
    } else if cfg!(target_os = "macos") {
        Some(
            dirs::home_dir()?
                .join("Library")
                .join("Android")
                .join("sdk"),
        )
    } else {
        Some(dirs::home_dir()?.join("Android").join("Sdk"))
    }
}

pub(crate) fn find() -> Option<PathBuf> {
    candidates().into_iter().find(|d| adb_in(d).is_file())
}

/// A command with no stdin and no console window of its own.
pub(crate) fn command(program: impl AsRef<OsStr>) -> Command {
    let mut c = Command::new(program);
    c.stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// Runs a tool to the end and returns its stdout; a failure exit or a
/// timeout is an error carrying what it printed.
pub(crate) async fn run(
    tool: &'static str,
    mut cmd: Command,
    limit: Duration,
) -> Result<Vec<u8>, AndroidError> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = cmd
        .spawn()
        .map_err(|source| AndroidError::Spawn { tool, source })?;
    let output = match tokio::time::timeout(limit, child.wait_with_output()).await {
        Ok(output) => output?,
        Err(_) => {
            return Err(AndroidError::Tool {
                tool,
                message: format!("no answer after {} s", limit.as_secs()),
            });
        }
    };
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(AndroidError::Tool {
            tool,
            message: failure_text(&output.stdout, &output.stderr, output.status),
        })
    }
}

pub(crate) fn failure_text(
    stdout: &[u8],
    stderr: &[u8],
    status: std::process::ExitStatus,
) -> String {
    let text = [stderr, stdout]
        .iter()
        .map(|b| String::from_utf8_lossy(b).trim().to_owned())
        .find(|s| !s.is_empty());
    match text {
        Some(t) => t,
        None => format!("exited with {status}"),
    }
}

/// The newest `build-tools/<version>` folder holding `tool`.
pub(crate) fn newest_build_tool(sdk: &Path, tool: &str) -> Option<PathBuf> {
    let mut best: Option<(Vec<u64>, PathBuf)> = None;
    for entry in std::fs::read_dir(sdk.join("build-tools")).ok()?.flatten() {
        let path = entry.path().join(exe(tool));
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let version = version_key(&name);
        if best.as_ref().is_none_or(|(v, _)| version > *v) {
            best = Some((version, path));
        }
    }
    best.map(|(_, p)| p)
}

/// `35.0.0` → [35, 0, 0]; `36.0.0-rc1` sorts below `36.0.0`.
fn version_key(name: &str) -> Vec<u64> {
    let (main, pre) = match name.split_once('-') {
        Some((m, _)) => (m, true),
        None => (name, false),
    };
    let mut key: Vec<u64> = main.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    key.resize(3, 0);
    key.push(if pre { 0 } else { 1 });
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_sort() {
        assert!(version_key("36.0.0") > version_key("35.0.0"));
        assert!(version_key("36.0.0") > version_key("36.0.0-rc1"));
        assert!(version_key("36.1") > version_key("36.0.0"));
    }

    #[test]
    fn newest_tools_are_found() {
        let sdk = tempfile::tempdir().unwrap();
        for v in ["35.0.0", "36.0.0", "9.0.0", "37.0.0-rc1"] {
            let dir = sdk.path().join("build-tools").join(v);
            std::fs::create_dir_all(&dir).unwrap();
            if v != "37.0.0-rc1" {
                std::fs::write(dir.join(exe("aapt2")), b"").unwrap();
            }
        }
        let found = newest_build_tool(sdk.path(), "aapt2").unwrap();
        assert_eq!(
            found,
            sdk.path()
                .join("build-tools")
                .join("36.0.0")
                .join(exe("aapt2"))
        );
        assert_eq!(newest_build_tool(sdk.path(), "nope"), None);
    }
}
