//! rig desktop app: a window showing the same web UI that rigd serves at
//! `/`. The UI talks to the local rigd directly over its WebSocket; this
//! shell tells it where rigd is, hands it the local token, starts the
//! bundled rigd when none answers, and checks for app updates
//! (docs/decisions/003-desktop-app.md, 011-packaging.md).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_os = "macos"))]
mod daemon;
mod feedback;
#[cfg(target_os = "macos")]
mod mac_daemon;
mod project_menu;
mod setup;
mod update;

use rig_core::client::local_url;
#[cfg(not(target_os = "macos"))]
use rig_core::{Config, auth, config};
use serde::Serialize;
#[cfg(target_os = "macos")]
use tauri::Manager;
use tauri_plugin_autostart::ManagerExt;

#[derive(Debug, Serialize)]
struct Connection {
    url: String,
    /// `None` until a rigd has run once and created it.
    token: Option<String>,
    /// Whether something answers on the port.
    running: bool,
    /// Where a rigd the app starts writes its log.
    log: String,
}

fn valid_login_url(value: &str) -> bool {
    let Ok(url) = tauri::Url::parse(value) else {
        return false;
    };
    let authority = value
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(""));
    url.scheme() == "https"
        && matches!(url.host_str(), Some("chatgpt.com" | "auth.openai.com"))
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && authority.is_some_and(|part| !part.contains('@'))
}

/// Called only after the user chooses to connect their account.
#[tauri::command]
fn open_codex_login(url: String) -> Result<(), String> {
    if !valid_login_url(&url) {
        return Err("Invalid login URL.".into());
    }
    #[cfg(target_os = "macos")]
    {
        use std::io::Write;
        // The URL goes over stdin, not in argv, so process listings do not
        // disclose OAuth query parameters. JSON encoding makes it a JS literal.
        let encoded = serde_json::to_string(&url).map_err(|_| "Could not open the login page.")?;
        let script = format!(
            "ObjC.import('AppKit'); if (!$.NSWorkspace.sharedWorkspace.openURL($.NSURL.URLWithString({encoded}))) throw new Error('open failed');"
        );
        let mut child = std::process::Command::new("/usr/bin/osascript")
            .args(["-l", "JavaScript"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|_| "Could not open the login page.")?;
        let write_result = child
            .stdin
            .take()
            .ok_or("Could not open the login page.")?
            .write_all(script.as_bytes());
        let status = child.wait().map_err(|_| "Could not open the login page.")?;
        if write_result.is_err() {
            return Err("Could not open the login page.".into());
        }
        if status.success() {
            Ok(())
        } else {
            Err("Could not open the login page.".into())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err("Opening the login page is unavailable on this platform.".into())
    }
}

/// Opens only a fixed vendor guide; this does not download or run an installer.
#[tauri::command]
async fn open_provider_guide(provider: String) -> Result<(), String> {
    let url = provider_guide_url(&provider).ok_or("Unknown installation guide.")?;
    #[cfg(target_os = "macos")]
    {
        setup::open_url(url)
            .await
            .map_err(|_| "Could not open the installation guide.".into())
    }
    #[cfg(target_os = "linux")]
    let mut command = std::process::Command::new("xdg-open");
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut cmd = std::process::Command::new("rundll32.exe");
        cmd.arg("url.dll,FileProtocolHandler");
        cmd
    };
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        command
            .arg(url)
            .spawn()
            .map_err(|_| "Could not open the installation guide.".to_string())?;
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = url;
        Err("Opening installation guides is unavailable on this platform.".into())
    }
}

fn provider_guide_url(provider: &str) -> Option<&'static str> {
    match provider {
        "codex" => Some("https://developers.openai.com/codex/cli/"),
        "claude" => Some("https://code.claude.com/docs/en/setup"),
        "git" => Some("https://git-scm.com/install/mac"),
        "xcode" => Some("https://developer.apple.com/xcode/"),
        _ => None,
    }
}

#[cfg(not(target_os = "macos"))]
fn load_config() -> Result<(Config, std::path::PathBuf), String> {
    let config = Config::load().map_err(|e| format!("cannot load the rig config: {e}"))?;
    let home = config::rig_home().map_err(|e| e.to_string())?;
    Ok((config, home))
}

/// Where the local rigd listens, the token it accepts, and whether it runs.
#[tauri::command]
#[cfg(not(target_os = "macos"))]
async fn connection() -> Result<Connection, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let (config, home) = load_config()?;
        let running = daemon::port_answers(config.daemon.port);
        let token = auth::read_local_token(&home).ok();
        if running && token.is_none() {
            return Err(format!(
                "something answers on port {} but there is no local token in {}",
                config.daemon.port,
                home.display()
            ));
        }
        Ok(Connection {
            url: local_url(config.daemon.port),
            token,
            running,
            log: daemon::log_path(&home).display().to_string(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Starts the bundled rigd unless one already answers, and waits for it.
#[tauri::command]
#[cfg(not(target_os = "macos"))]
async fn start_rigd(app: tauri::AppHandle) -> Result<(), String> {
    let version = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let (config, home) = load_config()?;
        daemon::ensure_running(config.daemon.port, &home, &version).map(|_| ())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
#[cfg(target_os = "macos")]
async fn connection(app: tauri::AppHandle) -> Result<Connection, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let info = app.state::<mac_daemon::Daemon>().connection()?;
        Ok(Connection {
            url: local_url(info.port),
            token: info.token,
            running: info.running,
            log: info.log.display().to_string(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
#[cfg(target_os = "macos")]
async fn start_rigd(app: tauri::AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = app.path().app_data_dir().map_err(|e| e.to_string())?;
        app.state::<mac_daemon::Daemon>().start(&root)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Whether the app opens at login (off unless the user turns it on).
#[tauri::command]
fn autostart(app: tauri::AppHandle, enable: Option<bool>) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    if enable == Some(true) {
        return Err("Open at login is unavailable in this local desktop build.".into());
    }
    let launcher = app.autolaunch();
    match enable {
        Some(true) => launcher.enable(),
        Some(false) => launcher.disable(),
        None => Ok(()),
    }
    .map_err(|e| e.to_string())?;
    launcher.is_enabled().map_err(|e| e.to_string())
}

fn main() {
    let builder = tauri::Builder::default()
        // "Add project" opens the system's folder picker.
        .plugin(tauri_plugin_dialog::init())
        // Desktop notifications when an agent needs the user.
        .plugin(tauri_plugin_notification::init())
        // Updates from GitHub Releases (update.rs); inert without a pubkey.
        .plugin(tauri_plugin_updater::Builder::new().build())
        // "Open rig at login" in the palette; nothing is registered until then.
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .menu(project_menu::menu)
        .on_menu_event(project_menu::handle)
        .manage(update::Pending::default())
        .invoke_handler(tauri::generate_handler![
            connection,
            start_rigd,
            autostart,
            open_codex_login,
            feedback::haptic_feedback,
            open_provider_guide,
            setup::mac_setup_status,
            setup::open_mac_settings,
            project_menu::clone_github,
            project_menu::create_project,
            update::update_check,
            update::update_install
        ]);
    #[cfg(target_os = "macos")]
    let builder = builder.manage(mac_daemon::Daemon::default());
    let app = builder
        .build(tauri::generate_context!())
        .expect("the rig window failed to start");
    app.run(|app, event| {
        #[cfg(target_os = "macos")]
        if matches!(event, tauri::RunEvent::Exit) {
            app.state::<mac_daemon::Daemon>().stop();
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (app, event);
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn installation_guides_are_fixed_to_known_tools() {
        assert_eq!(
            super::provider_guide_url("codex"),
            Some("https://developers.openai.com/codex/cli/")
        );
        assert_eq!(
            super::provider_guide_url("claude"),
            Some("https://code.claude.com/docs/en/setup")
        );
        assert_eq!(
            super::provider_guide_url("git"),
            Some("https://git-scm.com/install/mac")
        );
        assert_eq!(
            super::provider_guide_url("xcode"),
            Some("https://developer.apple.com/xcode/")
        );
        assert_eq!(super::provider_guide_url("https://example.com"), None);
    }
    #[test]
    fn login_urls_are_limited_to_official_https_hosts() {
        use super::valid_login_url;
        assert!(valid_login_url("https://chatgpt.com/auth?code=example"));
        assert!(valid_login_url("https://auth.openai.com/authorize"));
        for url in [
            "http://chatgpt.com/",
            "https://chatgpt.com.evil.example/",
            "https://chatgpt.com@evil.example/",
            "https://@chatgpt.com/",
            "https://user@chatgpt.com/",
            "https://chatgpt.com:444/",
            "file:///tmp/a",
        ] {
            assert!(!valid_login_url(url));
        }
    }
    /// The app ships with the daemon it bundles, so their versions match:
    /// bump `version` in app/src-tauri/Cargo.toml with the workspace's.
    #[test]
    fn the_app_version_follows_the_workspace() {
        let root = include_str!("../../../Cargo.toml");
        let section = root
            .split("[workspace.package]")
            .nth(1)
            .expect("the root Cargo.toml has [workspace.package]");
        let version = section
            .lines()
            .find_map(|l| l.trim().strip_prefix("version = "))
            .expect("[workspace.package] has a version")
            .trim_matches('"');
        assert_eq!(env!("CARGO_PKG_VERSION"), version);
    }
}
