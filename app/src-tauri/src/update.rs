//! Updates from GitHub Releases through `tauri-plugin-updater`
//! (docs/decisions/011-packaging.md). The UI calls these two commands; the
//! plugin's own JavaScript commands are not granted to the window.
//!
//! An update is only trusted when signed with the key whose public half is
//! `plugins.updater.pubkey` in tauri.conf.json. A build without that key
//! (every local build until the maintainers set one) reports updates as
//! "not set up" instead of checking.

use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Runtime, State};
use tauri_plugin_updater::{Update, UpdaterExt};

/// The update found by the last check, kept for the install.
#[derive(Default)]
pub struct Pending(Mutex<Option<Update>>);

#[derive(Debug, Serialize)]
pub struct UpdateInfo {
    version: String,
    current: String,
    notes: Option<String>,
}

/// Whether this build carries an updater public key.
pub fn configured<R: Runtime>(app: &AppHandle<R>) -> bool {
    pubkey_set(app.config().plugins.0.get("updater"))
}

/// `plugins.updater.pubkey` is present and not blank.
pub fn pubkey_set(updater: Option<&serde_json::Value>) -> bool {
    updater
        .and_then(|u| u.get("pubkey"))
        .and_then(|k| k.as_str())
        .is_some_and(|k| !k.trim().is_empty())
}

const NOT_SET_UP: &str = "updates are not set up in this build (no updater public key)";

/// Asks the release feed for a newer version; `None` when up to date.
#[tauri::command]
pub async fn update_check(
    app: AppHandle,
    pending: State<'_, Pending>,
) -> Result<Option<UpdateInfo>, String> {
    if !configured(&app) {
        return Err(NOT_SET_UP.into());
    }
    let updater = app.updater().map_err(|e| e.to_string())?;
    let found = updater.check().await.map_err(|e| e.to_string())?;
    let info = found.as_ref().map(|u| UpdateInfo {
        version: u.version.clone(),
        current: u.current_version.clone(),
        notes: u.body.clone(),
    });
    *pending.0.lock().unwrap_or_else(|p| p.into_inner()) = found;
    Ok(info)
}

/// Downloads and installs the update found by the last check, then
/// restarts the app. On Windows the installer closes the app itself.
/// rigd keeps running (it runs from its own copy), so agents survive.
#[tauri::command]
pub async fn update_install(app: AppHandle, pending: State<'_, Pending>) -> Result<(), String> {
    if !configured(&app) {
        return Err(NOT_SET_UP.into());
    }
    let update = pending.0.lock().unwrap_or_else(|p| p.into_inner()).take();
    let update = match update {
        Some(u) => u,
        None => {
            let updater = app.updater().map_err(|e| e.to_string())?;
            match updater.check().await.map_err(|e| e.to_string())? {
                Some(u) => u,
                None => return Err("rig is already up to date".into()),
            }
        }
    };
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| e.to_string())?;
    app.restart()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_empty_or_missing_key_means_not_set_up() {
        assert!(!pubkey_set(None));
        assert!(!pubkey_set(Some(&json!({}))));
        assert!(!pubkey_set(Some(&json!({ "pubkey": "  " }))));
        assert!(pubkey_set(Some(
            &json!({ "pubkey": "dW50cnVzdGVkIGNvbW1lbnQ=" })
        )));
    }

    #[test]
    fn the_shipped_config_points_at_github_releases() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let updater = &conf["plugins"]["updater"];
        assert_eq!(
            updater["endpoints"][0],
            "https://github.com/ManzoliW/open-bitrig/releases/latest/download/latest.json"
        );
        assert!(
            updater.get("pubkey").is_some(),
            "pubkey must stay in the config"
        );
        // Signed artifacts need the private key, which local builds lack;
        // the release workflow turns them on.
        assert_eq!(conf["bundle"]["createUpdaterArtifacts"], false);
    }
}
