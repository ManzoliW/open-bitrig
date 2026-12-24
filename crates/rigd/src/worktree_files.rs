//! Bounded, read-only worktree browsing. Git metadata and symlinks are never followed.
use rig_proto::methods::WorktreeFileEntry;
use rig_proto::methods::{WorktreeListResult, WorktreeReadResult};
use rig_proto::rpc::RpcError;
use std::io::Read;
use std::path::{Component, Path};

/// Larger files are neither shown nor searched.
const MAX_FILE: u64 = 1024 * 1024;
const MAX_ENTRIES: usize = 5000;

fn is_git(name: &str) -> bool {
    name.eq_ignore_ascii_case(".git")
}

fn sorted(mut entries: Vec<WorktreeFileEntry>) -> WorktreeListResult {
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    WorktreeListResult { entries }
}

fn entry(parent: &str, name: &str, is_dir: bool) -> WorktreeFileEntry {
    WorktreeFileEntry {
        name: name.to_owned(),
        path: if parent.is_empty() {
            name.to_owned()
        } else {
            format!("{parent}/{name}")
        },
        is_dir,
    }
}

/// The text of an opened file, within the limits.
fn text(mut file: std::fs::File) -> Result<String, RpcError> {
    let meta = file
        .metadata()
        .map_err(|_| RpcError::failed("Cannot inspect file"))?;
    if !meta.is_file() {
        return Err(RpcError::invalid_params("Select a regular file"));
    }
    if meta.len() > MAX_FILE {
        return Err(RpcError::failed("File exceeds the 1 MiB limit"));
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| RpcError::failed("Cannot read file"))?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(RpcError::failed("File exceeds the 1 MiB limit"));
    }
    if bytes.contains(&0) {
        return Err(RpcError::failed("Binary files cannot be displayed"));
    }
    String::from_utf8(bytes).map_err(|_| RpcError::failed("File is not UTF-8 text"))
}

#[cfg(unix)]
mod unix {
    use super::*;
    use rustix::fd::OwnedFd;
    use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
    use std::ffi::OsStr;

    fn components(path: &str) -> Result<Vec<&OsStr>, RpcError> {
        Path::new(path)
            .components()
            .map(|part| {
                let Component::Normal(name) = part else {
                    return Err(RpcError::invalid_params("Invalid relative path"));
                };
                if name.to_str().is_some_and(is_git) {
                    return Err(RpcError::invalid_params("Git metadata is not available"));
                }
                Ok(name)
            })
            .collect()
    }

    fn directory(root: &Path, components: &[&OsStr]) -> Result<OwnedFd, RpcError> {
        let flags = OFlags::RDONLY
            | OFlags::DIRECTORY
            | OFlags::NOFOLLOW
            | OFlags::CLOEXEC
            | OFlags::NONBLOCK;
        let mut dir = fs::open(root, flags, Mode::empty())
            .map_err(|_| RpcError::failed("Cannot open worktree directory"))?;
        for name in components {
            dir = fs::openat(&dir, *name, flags, Mode::empty()).map_err(|_| {
                RpcError::failed("Directory unavailable or symbolic link not supported")
            })?;
        }
        Ok(dir)
    }

    pub fn list(root: &Path, path: &str) -> Result<WorktreeListResult, RpcError> {
        let parts = components(path)?;
        let fd = directory(root, &parts)?;
        let mut dir = Dir::read_from(&fd).map_err(|_| RpcError::failed("Cannot read directory"))?;
        let mut entries = Vec::new();
        while let Some(item) = dir.read() {
            let item = item.map_err(|_| RpcError::failed("Cannot read directory entry"))?;
            let Ok(name) = item.file_name().to_str() else {
                continue;
            };
            if name == "." || name == ".." || is_git(name) {
                continue;
            }
            // The descriptor and NOFOLLOW prevent a concurrent symlink replacement from
            // escaping the selected worktree. Entries disappearing during a refresh are skipped.
            let Ok(stat) = fs::statat(&fd, item.file_name(), AtFlags::SYMLINK_NOFOLLOW) else {
                continue;
            };
            let ty = FileType::from_raw_mode(stat.st_mode);
            if ty != FileType::RegularFile && ty != FileType::Directory {
                continue;
            }
            entries.push(entry(path, name, ty == FileType::Directory));
            if entries.len() > MAX_ENTRIES {
                return Err(RpcError::failed("Directory contains too many entries"));
            }
        }
        Ok(sorted(entries))
    }

    pub fn read(root: &Path, path: &str) -> Result<WorktreeReadResult, RpcError> {
        let parts = components(path)?;
        let Some((name, parents)) = parts.split_last() else {
            return Err(RpcError::invalid_params("Select a file"));
        };
        let dir = directory(root, parents)?;
        let stat = fs::statat(&dir, *name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|_| RpcError::failed("Cannot inspect file"))?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
            return Err(RpcError::invalid_params("Select a regular file"));
        }
        // NONBLOCK prevents a FIFO or device substituted by another process from
        // hanging a worker before the opened descriptor's type can be checked.
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let fd = fs::openat(&dir, *name, flags, Mode::empty())
            .map_err(|_| RpcError::failed("Cannot open file or symbolic link not supported"))?;
        let content = text(std::fs::File::from(fd))?;
        Ok(WorktreeReadResult {
            path: path.to_owned(),
            content,
        })
    }
}

/// Where there is no `openat`: every part of the path is checked, then the
/// file is opened. A program running as this user could swap a folder for a
/// link in between, but it could read the target itself.
#[cfg(any(not(unix), test))]
mod portable {
    use super::*;
    use std::path::PathBuf;

    fn resolve(root: &Path, path: &str) -> Result<PathBuf, RpcError> {
        let invalid = || RpcError::invalid_params("Invalid relative path");
        let unavailable = || RpcError::failed("Path unavailable or symbolic link not supported");
        let mut full = dunce::canonicalize(root)
            .map_err(|_| RpcError::failed("Cannot open worktree directory"))?;
        for part in Path::new(path).components() {
            let Component::Normal(name) = part else {
                return Err(invalid());
            };
            let name = name.to_str().ok_or_else(invalid)?;
            // `file:stream` names a hidden part of a file on Windows.
            if cfg!(windows) && name.contains(':') {
                return Err(invalid());
            }
            if is_git(name) {
                return Err(RpcError::invalid_params("Git metadata is not available"));
            }
            let parent = full.clone();
            full.push(name);
            // Also true of a Windows junction.
            let meta = std::fs::symlink_metadata(&full).map_err(|_| unavailable())?;
            if meta.file_type().is_symlink() {
                return Err(unavailable());
            }
            // Windows has other names for the same file (`GIT~1` and `.git.`
            // are `.git`, `NUL` is a device): only its real one is taken.
            let real = dunce::canonicalize(&full).map_err(|_| unavailable())?;
            let same = real.parent() == Some(&parent)
                && real
                    .file_name()
                    .and_then(|real| real.to_str())
                    .is_some_and(|real| real.to_lowercase() == name.to_lowercase());
            if !same {
                return Err(unavailable());
            }
            full = real;
        }
        Ok(full)
    }

    pub fn list(root: &Path, path: &str) -> Result<WorktreeListResult, RpcError> {
        let dir = resolve(root, path)?;
        let read = std::fs::read_dir(dir).map_err(|_| RpcError::failed("Cannot read directory"))?;
        let mut entries = Vec::new();
        for item in read {
            let item = item.map_err(|_| RpcError::failed("Cannot read directory entry"))?;
            let name = item.file_name();
            let (Some(name), Ok(ty)) = (name.to_str(), item.file_type()) else {
                continue;
            };
            if is_git(name) || ty.is_symlink() || !(ty.is_file() || ty.is_dir()) {
                continue;
            }
            entries.push(entry(path, name, ty.is_dir()));
            if entries.len() > MAX_ENTRIES {
                return Err(RpcError::failed("Directory contains too many entries"));
            }
        }
        Ok(sorted(entries))
    }

    pub fn read(root: &Path, path: &str) -> Result<WorktreeReadResult, RpcError> {
        if path.is_empty() {
            return Err(RpcError::invalid_params("Select a file"));
        }
        let full = resolve(root, path)?;
        if !std::fs::symlink_metadata(&full).is_ok_and(|meta| meta.is_file()) {
            return Err(RpcError::invalid_params("Select a regular file"));
        }
        let file = std::fs::File::open(&full).map_err(|_| RpcError::failed("Cannot open file"))?;
        Ok(WorktreeReadResult {
            path: path.to_owned(),
            content: text(file)?,
        })
    }
}

#[cfg(not(unix))]
pub use portable::{list, read};
#[cfg(unix)]
pub use unix::{list, read};

#[cfg(test)]
mod tests {
    use super::*;

    type List = fn(&Path, &str) -> Result<WorktreeListResult, RpcError>;
    type Read = fn(&Path, &str) -> Result<WorktreeReadResult, RpcError>;
    /// Both ways to open files, where both compile.
    const WAYS: &[(List, Read)] = &[
        (portable::list, portable::read),
        #[cfg(unix)]
        (unix::list, unix::read),
    ];

    #[test]
    fn lists_and_reads_bounded_text_without_git_metadata() {
        for (list, read) in WAYS {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join("src")).unwrap();
            std::fs::write(dir.path().join("src/a.txt"), "hello\nworld").unwrap();
            std::fs::write(dir.path().join(".Git"), "metadata").unwrap();
            std::fs::write(dir.path().join("binary"), [0, 1]).unwrap();
            let entries = list(dir.path(), "").unwrap().entries;
            let names: Vec<_> = entries.iter().map(|e| (&*e.name, e.is_dir)).collect();
            assert_eq!(names, [("src", true), ("binary", false)]);
            assert_eq!(
                list(dir.path(), "src").unwrap().entries[0].path,
                "src/a.txt"
            );
            assert_eq!(
                read(dir.path(), "src/a.txt").unwrap().content,
                "hello\nworld"
            );
            for path in [
                "",
                "src",
                "gone",
                "../outside",
                "src/../../outside",
                "/etc/passwd",
                ".git",
                ".Git",
                "binary",
            ] {
                assert!(read(dir.path(), path).is_err(), "{path}");
            }
            std::fs::write(dir.path().join("large"), vec![b'x'; MAX_FILE as usize + 1]).unwrap();
            assert!(read(dir.path(), "large").is_err());
        }
    }

    #[cfg(windows)]
    #[test]
    fn other_windows_names_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".git/config"), "secret").unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
        assert!(read(dir.path(), "A.TXT").is_ok());
        for path in [
            "a.txt:stream",
            "a.txt::$DATA",
            ".git./config",
            ".git /config",
            "GIT~1/config",
            "NUL",
            "C:\\Windows\\win.ini",
            "C:win.ini",
            "\\\\localhost\\c$\\Windows\\win.ini",
            "..\\a.txt",
        ] {
            assert!(read(dir.path(), path).is_err(), "{path}");
        }
        // A junction needs no administrator rights, unlike a link.
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("b.txt"), "secret").unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(dir.path().join("junction"))
            .arg(outside.path())
            .status()
            .unwrap();
        assert!(made.success());
        assert!(read(dir.path(), "junction/b.txt").is_err());
        assert!(list(dir.path(), "junction").is_err());
        let names = list(dir.path(), "").unwrap().entries;
        assert_eq!(names.len(), 1, "{names:?}");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_and_fifo() {
        for (list, read) in WAYS {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("file"), "hello").unwrap();
            std::os::unix::fs::symlink(dir.path().join("file"), dir.path().join("link")).unwrap();
            std::os::unix::fs::symlink("/etc", dir.path().join("external")).unwrap();
            assert!(
                std::process::Command::new("mkfifo")
                    .arg(dir.path().join("fifo"))
                    .status()
                    .unwrap()
                    .success()
            );
            assert_eq!(list(dir.path(), "").unwrap().entries.len(), 1);
            for path in ["link", "external/passwd", "fifo"] {
                assert!(read(dir.path(), path).is_err(), "{path}");
            }
            assert!(list(dir.path(), "external").is_err());
        }
    }
}
