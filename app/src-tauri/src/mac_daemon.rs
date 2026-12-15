//! Private local daemon for the macOS desktop process.
use std::{
    fs,
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

use rig_core::auth;
use std::os::unix::fs::DirBuilderExt;

struct Running {
    child: Child,
    home: PathBuf,
    port: u16,
    projects: ProjectStorage,
}

struct ProjectStorage {
    directory: PathBuf,
    _lock: fs::File,
}

impl ProjectStorage {
    fn acquire(root: &Path) -> Result<Self, String> {
        let directory = root.join("project-state");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)
            .map_err(|e| format!("Cannot create project storage: {e}"))?;
        let lock = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("lock"))
            .map_err(|e| format!("Cannot open project lock: {e}"))?;
        lock.try_lock().map_err(|_| "Another OpenBitRig window is using project storage. Close it before opening another instance.".to_string())?;
        Ok(Self {
            directory,
            _lock: lock,
        })
    }

    fn restore(&self, home: &Path) -> Result<(), String> {
        let src = self.directory.join(rig_core::projects::PROJECTS_FILE);
        if src.exists() {
            rig_core::projects::ProjectStore::load(&self.directory)
                .map_err(|_| "Saved projects are invalid.")?;
            fs::copy(src, home.join(rig_core::projects::PROJECTS_FILE))
                .map_err(|e| format!("Cannot restore projects: {e}"))?;
        }
        Ok(())
    }

    fn save(&self, home: &Path) -> Result<(), String> {
        let src = home.join(rig_core::projects::PROJECTS_FILE);
        if !src.exists() {
            return Ok(());
        }
        rig_core::projects::ProjectStore::load(home)
            .map_err(|_| "Project list is invalid; the previous saved list was preserved.")?;
        let temp = self.directory.join(format!(
            "projects-{}.tmp",
            auth::generate_token().map_err(|_| "Cannot save projects.")?
        ));
        fs::copy(src, &temp).map_err(|e| format!("Cannot save projects: {e}"))?;
        fs::rename(
            &temp,
            self.directory.join(rig_core::projects::PROJECTS_FILE),
        )
        .map_err(|e| format!("Cannot save projects: {e}"))?;
        Ok(())
    }
}

impl Drop for ProjectStorage {
    fn drop(&mut self) {
        // A subprocess forked by another thread can briefly inherit the open
        // file description before exec closes its descriptor. Explicitly
        // release the advisory lock so that inheritance cannot extend it
        // past this storage owner's lifetime.
        let _ = self._lock.unlock();
    }
}

fn stop_child(child: &mut Child) {
    if matches!(child.try_wait(), Ok(None)) {
        // rigd handles SIGINT by stopping its own agents before exiting.
        let _ = Command::new("/bin/kill")
            .args(["-INT", &child.id().to_string()])
            .status();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
    }
    let _ = child.wait();
}
#[derive(Default)]
pub struct Daemon(Mutex<Option<Running>>);

pub struct Connection {
    pub port: u16,
    pub token: Option<String>,
    pub running: bool,
    pub log: PathBuf,
}

fn owns_listener(pid: u32, port: u16) -> bool {
    // A bare TCP connection proves neither daemon identity nor ownership.
    Command::new("/usr/sbin/lsof")
        .args([
            "-nP",
            "-a",
            "-p",
            &pid.to_string(),
            &format!("-iTCP:{port}"),
            "-sTCP:LISTEN",
            "-t",
        ])
        .output()
        .is_ok_and(|out| {
            out.status.success()
                && String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .any(|line| line.trim() == pid.to_string())
        })
}

impl Daemon {
    pub fn connection(&self) -> Result<Connection, String> {
        let mut guard = self.0.lock().map_err(|_| "daemon state unavailable")?;
        if let Some(run) = guard.as_mut() {
            let running = run.child.try_wait().map_err(|e| e.to_string())?.is_none()
                && owns_listener(run.child.id(), run.port);
            let token = if running {
                Some(
                    auth::read_local_token(&run.home)
                        .map_err(|_| "cannot read private daemon token")?,
                )
            } else {
                None
            };
            Ok(Connection {
                port: run.port,
                token,
                running,
                log: run.home.join("logs/rigd.log"),
            })
        } else {
            Ok(Connection {
                port: 0,
                token: None,
                running: false,
                log: PathBuf::new(),
            })
        }
    }

    pub fn start(&self, root: &Path) -> Result<(), String> {
        let mut guard = self.0.lock().map_err(|_| "daemon state unavailable")?;
        if let Some(run) = guard.as_mut() {
            if run.child.try_wait().map_err(|e| e.to_string())?.is_none() {
                return if owns_listener(run.child.id(), run.port) {
                    Ok(())
                } else {
                    Err(
                        "Private daemon is running but its local listener could not be verified."
                            .into(),
                    )
                };
            }
        }
        if let Some(previous) = guard.take() {
            previous.projects.save(&previous.home)?;
        }
        let projects = ProjectStorage::acquire(root)?;
        let nonce =
            auth::generate_token().map_err(|_| "cannot create a private daemon instance")?;
        let instances = root.join("instances");
        fs::create_dir_all(&instances)
            .map_err(|e| format!("cannot create private storage: {e}"))?;
        let home = instances.join(nonce);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&home)
            .map_err(|e| format!("cannot create private storage: {e}"))?;
        fs::create_dir_all(home.join("logs"))
            .map_err(|e| format!("cannot create private storage: {e}"))?;
        projects.restore(&home)?;
        let reservation = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| format!("cannot select a local port: {e}"))?;
        let port = reservation.local_addr().map_err(|e| e.to_string())?.port();
        let config = home.join("config.toml");
        fs::write(&config, format!("[daemon]\nbind = \"127.0.0.1\"\nport = {port}\n[node]\nbind = \"127.0.0.1\"\nport = 0\ndiscovery = false\n")) .map_err(|e| e.to_string())?;
        let program = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .parent()
            .ok_or("app has no executable directory")?
            .join("rigd");
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(home.join("logs/rigd.log"))
            .map_err(|e| e.to_string())?;
        let stderr = log.try_clone().map_err(|e| e.to_string())?;
        // rigd has no inherited-listener support. Drop reservation just before spawn;
        // a conflict is an error and never authorizes use of the other listener.
        drop(reservation);
        let mut child = Command::new(&program)
            .arg("--config")
            .arg(&config)
            .env("RIG_HOME", &home)
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(stderr)
            .current_dir(&home)
            .spawn()
            .map_err(|e| format!("cannot start bundled daemon: {e}"))?;
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    return Err(format!("Private daemon exited during startup ({status})."));
                }
                Err(_) => {
                    stop_child(&mut child);
                    return Err("Cannot inspect private daemon during startup.".into());
                }
                Ok(None) => {}
            }
            if owns_listener(child.id(), port) && home.join("local-token").exists() {
                break;
            }
            if start.elapsed() >= Duration::from_secs(20) {
                stop_child(&mut child);
                return Err(
                    "Private daemon did not become ready; its port may be occupied.".into(),
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        *guard = Some(Running {
            child,
            home,
            port,
            projects,
        });
        Ok(())
    }

    pub fn stop(&self) {
        if let Ok(mut guard) = self.0.lock() {
            if let Some(mut run) = guard.take() {
                stop_child(&mut run.child);
                if let Err(error) = run.projects.save(&run.home) {
                    eprintln!("{error}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_listener_is_not_a_ready_daemon() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        assert!(!owns_listener(child.id(), port));
        let home = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let daemon = Daemon(Mutex::new(Some(Running {
            child,
            home: home.path().to_owned(),
            port,
            projects: ProjectStorage::acquire(root.path()).unwrap(),
        })));
        let connection = daemon.connection().unwrap();
        assert!(!connection.running);
        assert!(connection.token.is_none());
        daemon.stop();
        assert!(TcpListener::bind(("127.0.0.1", port)).is_err());
    }

    #[test]
    fn projects_survive_normal_restart_and_storage_is_exclusive() {
        let root = tempfile::tempdir().unwrap();
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let storage = ProjectStorage::acquire(root.path()).unwrap();
        assert!(ProjectStorage::acquire(root.path()).is_err());
        let mut store = rig_core::projects::ProjectStore::load(first.path()).unwrap();
        store.add(Path::new("/tmp/OpenBitRig-example"));
        store.save(first.path()).unwrap();
        storage.save(first.path()).unwrap();
        drop(storage);
        let storage = ProjectStorage::acquire(root.path()).unwrap();
        storage.restore(second.path()).unwrap();
        assert_eq!(
            rig_core::projects::ProjectStore::load(second.path())
                .unwrap()
                .list()[0]
                .path,
            "/tmp/OpenBitRig-example"
        );
    }

    #[test]
    fn recognises_listener_owned_by_this_process() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        assert!(owns_listener(
            std::process::id(),
            listener.local_addr().unwrap().port()
        ));
    }
}
impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop();
    }
}
