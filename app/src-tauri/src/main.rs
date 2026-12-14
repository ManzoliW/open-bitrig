//! rig desktop app: a window showing the same web UI that rigd serves at
//! `/`. The UI talks to the local rigd directly over its WebSocket; this
//! shell only tells it where rigd is and hands it the local token.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use rig_core::client::local_url;
use rig_core::{Config, auth, config};
use serde::Serialize;

#[derive(Debug, Serialize)]
struct Connection {
    url: String,
    token: String,
}

/// Where the local rigd listens, and the token it accepts.
#[tauri::command]
fn connection() -> Result<Connection, String> {
    let config = Config::load().map_err(|e| format!("cannot load the rig config: {e}"))?;
    let home = config::rig_home().map_err(|e| e.to_string())?;
    let token = auth::read_local_token(&home).map_err(|_| {
        format!(
            "no local token in {}; start `rigd` once to create it",
            home.display()
        )
    })?;
    Ok(Connection {
        url: local_url(config.daemon.port),
        token,
    })
}

fn main() {
    tauri::Builder::default()
        // "Add project" opens the system's folder picker.
        .plugin(tauri_plugin_dialog::init())
        // Desktop notifications when an agent needs the user.
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![connection])
        .run(tauri::generate_context!())
        .expect("the rig window failed to start");
}
