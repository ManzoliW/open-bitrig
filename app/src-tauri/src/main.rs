//! rig desktop app: a window showing the same web UI that rigd serves at
//! `/`. The UI talks to the local rigd directly over its WebSocket; this
//! shell tells it where rigd is, hands it the local token, starts the
//! bundled rigd when none answers, and checks for app updates
//! (docs/decisions/003-desktop-app.md, 011-packaging.md).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod daemon;
mod update;

use rig_core::client::local_url;
use rig_core::{Config, auth, config};
use serde::Serialize;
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

fn load_config() -> Result<(Config, std::path::PathBuf), String> {
    let config = Config::load().map_err(|e| format!("cannot load the rig config: {e}"))?;
    let home = config::rig_home().map_err(|e| e.to_string())?;
    Ok((config, home))
}

/// Where the local rigd listens, the token it accepts, and whether it runs.
#[tauri::command]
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
async fn start_rigd(app: tauri::AppHandle) -> Result<(), String> {
    let version = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let (config, home) = load_config()?;
        daemon::ensure_running(config.daemon.port, &home, &version).map(|_| ())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Whether the app opens at login (off unless the user turns it on).
#[tauri::command]
fn autostart(app: tauri::AppHandle, enable: Option<bool>) -> Result<bool, String> {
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
    tauri::Builder::default()
        // "Add project" opens the system's folder picker.
        .plugin(tauri_plugin_dialog::init())
        // Desktop notifications when an agent needs the user.
        .plugin(tauri_plugin_notification::init())
        // Updates from GitHub Releases (update.rs); inert without a pubkey.
        .plugin(tauri_plugin_updater::Builder::new().build())
        // "Open rig at login" in the palette; nothing is registered until then.
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .manage(update::Pending::default())
        .invoke_handler(tauri::generate_handler![
            connection,
            start_rigd,
            autostart,
            update::update_check,
            update::update_install
        ])
        .run(tauri::generate_context!())
        .expect("the rig window failed to start");
}

#[cfg(test)]
mod tests {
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
