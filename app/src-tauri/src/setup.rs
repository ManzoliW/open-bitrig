//! Passive first-run checks. No tool invocation, project access or TCC probes.

#[derive(serde::Serialize)]
pub(crate) struct MacSetupStatus {
    git: Option<bool>,
    xcode: Option<bool>,
}

#[cfg(target_os = "macos")]
fn executable(path: &std::path::Path) -> Option<bool> {
    use std::os::unix::fs::PermissionsExt;
    match path.metadata() {
        Ok(info) => Some(info.is_file() && info.permissions().mode() & 0o111 != 0),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

#[cfg(target_os = "macos")]
fn detect(
    path: Option<&std::ffi::OsStr>,
    check: impl Fn(&std::path::Path) -> Option<bool>,
) -> MacSetupStatus {
    use std::path::Path;

    // An unreadable location makes the result unknown unless another one matches.
    fn found(values: impl IntoIterator<Item = Option<bool>>) -> Option<bool> {
        let mut result = Some(false);
        for value in values {
            match value {
                Some(true) => return Some(true),
                Some(false) => (),
                None => result = None,
            }
        }
        result
    }

    let xcode_bins = [
        Path::new("/Applications/Xcode.app/Contents/Developer/usr/bin"),
        Path::new("/Applications/Xcode-beta.app/Contents/Developer/usr/bin"),
    ];
    let xcode = found(xcode_bins.map(|bin| check(&bin.join("xcodebuild"))));
    let git = path.and_then(|path| {
        // Don't visit arbitrary PATH entries (network shares, protected folders).
        // /usr/bin/git is a shim that can prompt to install developer tools.
        let on_path = |dir: &str| std::env::split_paths(path).any(|entry| entry == Path::new(dir));
        let candidates = ["/opt/homebrew/bin", "/usr/local/bin"]
            .into_iter()
            .filter(|dir| on_path(dir))
            .map(|dir| check(&Path::new(dir).join("git")));
        let apple_git = || {
            if !on_path("/usr/bin") {
                return Some(false);
            }
            if !check(Path::new("/usr/bin/git"))? {
                return Some(false);
            }
            found(
                xcode_bins
                    .into_iter()
                    .chain([Path::new("/Library/Developer/CommandLineTools/usr/bin")])
                    .map(|bin| check(&bin.join("git"))),
            )
        };
        found(candidates.chain(std::iter::once_with(apple_git)))
    });
    MacSetupStatus { git, xcode }
}

#[tauri::command]
pub(crate) async fn mac_setup_status() -> Result<MacSetupStatus, String> {
    #[cfg(target_os = "macos")]
    {
        tauri::async_runtime::spawn_blocking(|| {
            detect(std::env::var_os("PATH").as_deref(), executable)
        })
        .await
        .map_err(|_| "Could not check developer tools.".into())
    }
    #[cfg(not(target_os = "macos"))]
    Err("Developer tool checks require macOS.".into())
}

#[cfg(any(target_os = "macos", test))]
fn settings_url(pane: &str) -> Option<&'static str> {
    match pane {
        "notifications" => {
            Some("x-apple.systempreferences:com.apple.Notifications-Settings.extension")
        }
        "files" => Some(
            "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_FilesAndFolders",
        ),
        // Local Network has no stable pane anchor. Open Privacy & Security.
        "network" => Some("x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension"),
        _ => None,
    }
}

#[tauri::command]
pub(crate) async fn open_mac_settings(pane: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let url = settings_url(&pane).ok_or("Unknown System Settings pane.")?;
        open_url(url)
            .await
            .map_err(|_| "Could not open System Settings.".into())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pane;
        Err("System Settings requires macOS.".into())
    }
}

/// Only for the fixed settings and guide URLs. Wait for Launch Services to
/// accept the request, so a missing handler can surface in the WebView.
#[cfg(target_os = "macos")]
pub(super) async fn open_url(url: &'static str) -> Result<(), ()> {
    tauri::async_runtime::spawn_blocking(move || {
        std::process::Command::new("/usr/bin/open")
            .arg(url)
            .status()
            .is_ok_and(|status| status.success())
            .then_some(())
            .ok_or(())
    })
    .await
    .unwrap_or(Err(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_setup_panes_can_be_opened() {
        for pane in ["files", "network", "notifications"] {
            let url = settings_url(pane).unwrap();
            assert!(url.starts_with("x-apple.systempreferences:com.apple."));
            assert!(!url.contains("Privacy_AllFiles"));
        }
        for value in [
            "",
            "https://example.com",
            "files?Privacy_AllFiles",
            "-a",
            "file:///tmp",
        ] {
            assert_eq!(settings_url(value), None);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn git_shim_alone_is_insufficient_and_arbitrary_path_entries_are_skipped() {
        let status = detect(Some("/Users/example/Documents:/usr/bin".as_ref()), |path| {
            assert!(!path.starts_with("/Users"));
            Some(path == std::path::Path::new("/usr/bin/git"))
        });
        assert_eq!(status.git, Some(false));
        assert_eq!(status.xcode, Some(false));
        let status = detect(Some("/usr/bin".as_ref()), |path| {
            Some(path.starts_with("/Applications/Xcode.app") || path.starts_with("/usr/bin"))
        });
        assert_eq!(status.git, Some(true));
        assert_eq!(status.xcode, Some(true));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn git_does_not_require_full_xcode_and_unreadable_tools_are_unknown() {
        let status = detect(Some("/usr/bin".as_ref()), |path| {
            Some(path.ends_with("git") && !path.starts_with("/Applications"))
        });
        assert_eq!(status.git, Some(true));
        assert_eq!(status.xcode, Some(false));
        let status = detect(Some("/opt/homebrew/bin".as_ref()), |path| {
            path.starts_with("/opt/homebrew").then_some(true)
        });
        assert_eq!(status.git, Some(true));
        assert_eq!(status.xcode, None);
        let status = detect(Some("/usr/bin".as_ref()), |_| None);
        assert_eq!(status.git, None);
        assert_eq!(status.xcode, None);
    }
}
