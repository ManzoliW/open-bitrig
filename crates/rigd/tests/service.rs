//! `rigd --service` as a real process, with its own rig home and port. No
//! service is registered with the system.

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Rigd(Child);

impl Drop for Rigd {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn start(home: &Path, config: &str, args: &[&str]) -> Rigd {
    std::fs::create_dir_all(home).unwrap();
    std::fs::write(home.join("config.toml"), config).unwrap();
    Rigd(
        Command::new(env!("CARGO_BIN_EXE_rigd"))
            .args(args)
            .env("RIG_HOME", home)
            .env_remove("RUST_LOG")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    )
}

fn config(port: u16) -> String {
    format!("[daemon]\nport = {port}\n[node]\nport = 0\ndiscovery = false\n")
}

fn answers(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(60), "waiting: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn log(home: &Path) -> String {
    std::fs::read_to_string(home.join("logs").join("rigd-service.log")).unwrap_or_default()
}

#[test]
fn the_service_waits_for_a_rigd_started_by_hand_and_takes_over() {
    let dir = tempfile::tempdir().unwrap();
    // A space and other alphabets, as in a user's name.
    let service_home = dir.path().join("João 日本").join(".rig");
    let port = free_port();
    let by_hand = start(&dir.path().join("hand"), &config(port), &[]);
    until("rigd by hand answers", || answers(port));

    let mut service = start(&service_home, &config(port), &["--service"]);
    until("the service waits", || {
        log(&service_home).contains("waiting until it stops")
    });
    assert!(service.0.try_wait().unwrap().is_none());
    assert!(!log(&service_home).contains("rigd listening"));

    drop(by_hand);
    until("the service takes over", || {
        log(&service_home).contains("rigd listening")
    });
    assert!(answers(port));
}

#[test]
fn a_service_that_cannot_start_says_why_in_its_log() {
    let dir = tempfile::tempdir().unwrap();
    let mut service = start(dir.path(), "[daemon]\nprot = 1\n", &["--service"]);
    assert!(!service.0.wait().unwrap().success());
    assert!(log(dir.path()).contains("unknown field `prot`"));
}

/// launchd and systemd stop a service with SIGTERM, and start it again only
/// when it fails: a clean end must look like one.
#[cfg(unix)]
#[test]
fn sigterm_is_a_clean_stop() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let mut service = start(dir.path(), &config(port), &["--service"]);
    until("the service answers", || answers(port));
    // It listens for the signal just after it starts to listen on the port.
    std::thread::sleep(Duration::from_millis(500));
    let pid = service.0.id().to_string();
    let kill = Command::new("kill").args(["-TERM", &pid]).status().unwrap();
    assert!(kill.success());
    assert!(service.0.wait().unwrap().success());
    assert!(log(dir.path()).contains("rigd stopped"));
}
