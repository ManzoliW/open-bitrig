//! Bounded, read-only worktree browsing. Git metadata and symlinks are never followed.
use rig_proto::methods::{WorktreeListResult, WorktreeReadResult};
use rig_proto::rpc::RpcError;
use std::path::Path;

#[cfg(unix)]
mod unix {
    use super::*;
    use rig_proto::methods::WorktreeFileEntry;
    use rustix::fd::OwnedFd;
    use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
    use std::ffi::OsStr;
    use std::io::Read;
    use std::path::Component;

    const MAX_FILE: u64 = 1024 * 1024;
    const MAX_ENTRIES: usize = 5000;

    fn components(path: &str) -> Result<Vec<&OsStr>, RpcError> {
        Path::new(path)
            .components()
            .map(|part| {
                let Component::Normal(name) = part else {
                    return Err(RpcError::invalid_params("Invalid relative path"));
                };
                if name
                    .to_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(".git"))
                {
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
            if name == "." || name == ".." || name.eq_ignore_ascii_case(".git") {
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
            let rel = if path.is_empty() {
                name.to_owned()
            } else {
                format!("{path}/{name}")
            };
            entries.push(WorktreeFileEntry {
                name: name.to_owned(),
                path: rel,
                is_dir: ty == FileType::Directory,
            });
            if entries.len() > MAX_ENTRIES {
                return Err(RpcError::failed("Directory contains too many entries"));
            }
        }
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(WorktreeListResult { entries })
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
        let mut file = std::fs::File::from(fd);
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
        let content =
            String::from_utf8(bytes).map_err(|_| RpcError::failed("File is not UTF-8 text"))?;
        Ok(WorktreeReadResult {
            path: path.to_owned(),
            content,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn lists_and_reads_bounded_text_without_git_metadata() {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join("src")).unwrap();
            std::fs::write(dir.path().join("src/a.txt"), "hello\nworld").unwrap();
            std::fs::write(dir.path().join(".Git"), "metadata").unwrap();
            std::fs::write(dir.path().join("binary"), [0, 1]).unwrap();
            assert_eq!(list(dir.path(), "").unwrap().entries.len(), 2);
            assert_eq!(
                read(dir.path(), "src/a.txt").unwrap().content,
                "hello\nworld"
            );
            for path in ["../outside", "/etc/passwd", ".git", ".Git", "binary"] {
                assert!(read(dir.path(), path).is_err());
            }
            std::fs::write(dir.path().join("large"), vec![b'x'; MAX_FILE as usize + 1]).unwrap();
            assert!(read(dir.path(), "large").is_err());
        }
        #[test]
        fn rejects_symlinks_and_fifo() {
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
            assert!(read(dir.path(), "link").is_err());
            assert!(read(dir.path(), "external/passwd").is_err());
            assert!(read(dir.path(), "fifo").is_err());
        }
    }
}

#[cfg(unix)]
pub use unix::{list, read};

#[cfg(not(unix))]
pub fn list(_root: &Path, _path: &str) -> Result<WorktreeListResult, RpcError> {
    Err(RpcError::failed(
        "Files browsing is not supported on Windows",
    ))
}

#[cfg(not(unix))]
pub fn read(_root: &Path, _path: &str) -> Result<WorktreeReadResult, RpcError> {
    Err(RpcError::failed(
        "Files browsing is not supported on Windows",
    ))
}
