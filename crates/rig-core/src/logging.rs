//! Logging setup shared by the `rigd` and `rig` binaries.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tracing_subscriber::EnvFilter;

/// A log file this big is moved to `<name>.1`, replacing the one before.
const LOG_MAX_BYTES: u64 = 10 * 1024 * 1024;

/// Starts logging to stderr.
///
/// `RUST_LOG` wins when set; otherwise `default_level` (for example `info`)
/// applies. Calling it twice is harmless: the second call does nothing.
pub fn init(default_level: &str) {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter(default_level))
        .with_writer(std::io::stderr)
        .with_target(false)
        .try_init();
}

/// Like [`init`], but to a file bounded in size, panics included: for a
/// `rigd` with no terminal.
pub fn init_to_file(default_level: &str, path: &Path) -> io::Result<()> {
    let file = BoundedFile::open(path)?;
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter(default_level))
        .with_writer(Mutex::new(file))
        .with_ansi(false)
        .with_target(false)
        .try_init();
    std::panic::set_hook(Box::new(|panic| tracing::error!("{panic}")));
    Ok(())
}

fn filter(default_level: &str) -> EnvFilter {
    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level))
}

/// A log file that never grows past a limit: a full one becomes `<name>.1`,
/// so at most two are kept.
#[derive(Debug)]
pub struct BoundedFile {
    path: PathBuf,
    file: File,
    size: u64,
    max: u64,
}

impl BoundedFile {
    /// Opens `path` for appending, creating its folder.
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::with_limit(path, LOG_MAX_BYTES)
    }

    fn with_limit(path: &Path, max: u64) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let size = file.metadata()?.len();
        Ok(Self {
            path: path.to_owned(),
            file,
            size,
            max,
        })
    }

    fn rotate(&mut self) -> io::Result<()> {
        let mut old = self.path.clone().into_os_string();
        old.push(".1");
        if fs::rename(&self.path, old).is_err() {
            // Something holds one of the files open (Windows): start over
            // in place rather than grow.
            File::create(&self.path)?;
        }
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.size = 0;
        Ok(())
    }
}

impl Write for BoundedFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.size > 0 && self.size + buf.len() as u64 > self.max {
            self.rotate()?;
        }
        let written = self.file.write(buf)?;
        self.size += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_log_is_moved_aside_and_only_two_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("logs").join("rigd.log");
        let mut log = BoundedFile::with_limit(&path, 10).unwrap();
        for line in ["one\n", "two\n", "three\n", "four\n", "five\n"] {
            log.write_all(line.as_bytes()).unwrap();
        }
        let read = |p: &Path| fs::read_to_string(p).unwrap();
        assert_eq!(read(&path), "four\nfive\n");
        assert_eq!(read(&path.with_extension("log.1")), "three\n");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);

        // A later start goes on where the last one stopped.
        let mut log = BoundedFile::with_limit(&path, 14).unwrap();
        log.write_all(b"six\n").unwrap();
        assert_eq!(read(&path), "four\nfive\nsix\n");
    }
}
