//! `rig-login`: starts `rigd` at login on Windows, without a console window
//! (docs/decisions/021-start-at-login.md). `rig service install` copies it
//! to the service's folder and registers that copy; nobody runs it by hand.
//! macOS and Linux have launchd and systemd for this.

// A program of the "windows" subsystem gets no console.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    if !cfg!(windows) {
        eprintln!("rig-login is only used on Windows; see `rig service --help`");
        return ExitCode::from(2);
    }
    let launched = std::env::current_exe().and_then(|exe| match exe.parent() {
        Some(dir) => rig_core::service::windows::launch(dir),
        None => Ok(()),
    });
    match launched {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
