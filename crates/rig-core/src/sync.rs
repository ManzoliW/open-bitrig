//! Sync of a project's files from the PC to a node.
//!
//! PC side: [`scan`] lists the files `git` would track (gitignore rules
//! apply) with their BLAKE3 hashes, re-hashing only files whose size or mtime
//! changed; [`encode_upload`] turns the files a node lacks into one zstd
//! stream, cut into chunks.
//!
//! Node side: [`NodeStore`] answers which files it lacks, receives uploads
//! into a staging folder (checking every hash) and commits them.
//!
//! See docs/decisions/004-pairing-and-sync.md.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rig_proto::methods::FileEntry;
use serde::{Deserialize, Serialize};

/// Uncompressed bytes read per step when encoding an upload.
const READ_CHUNK: usize = 256 * 1024;
/// zstd level: fast, still a good ratio for source code.
const ZSTD_LEVEL: i32 = 3;
/// Name of rig's own ignore file, read like `.gitignore`.
pub const IGNORE_FILE: &str = ".rigignore";

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("cannot walk the project: {0}")]
    Walk(String),
    #[error("unsafe path in manifest: {0:?}")]
    UnsafePath(String),
    #[error("{0:?} and {1:?} differ only in letter case, which the Mac's file system cannot hold")]
    CaseClash(String, String),
    #[error("{0} changed while it was being sent; sync again")]
    Changed(String),
    #[error("{0} arrived with the wrong content")]
    HashMismatch(String),
    #[error("the upload ended before {0} was complete")]
    Truncated(String),
    #[error("the upload has more data than its files")]
    Overflow,
    #[error("invalid upload data: {0}")]
    Decode(String),
    #[error("the node does not have {0}; sync again")]
    Missing(String),
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> SyncError + '_ {
    move |source| SyncError::Io {
        path: path.to_owned(),
        source,
    }
}

/// A project's id on a node: `<folder name>-<8 hex of BLAKE3(path)>`.
pub fn project_id(repo_root: &Path) -> String {
    let name: String = repo_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "project".to_owned())
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let hash = blake3::hash(repo_root.to_string_lossy().as_bytes()).to_hex();
    format!("{}-{}", name.trim_start_matches('.'), &hash[..8])
}

/// Checks that a manifest path stays inside the project on every OS.
pub fn validate_path(path: &str) -> Result<(), SyncError> {
    let bad = path.is_empty()
        || path.starts_with('/')
        || path.contains(['\\', ':', '\0'])
        || path
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..");
    if bad {
        Err(SyncError::UnsafePath(path.to_owned()))
    } else {
        Ok(())
    }
}

/// Checks a whole manifest: safe paths, no duplicates, no case clashes.
pub fn validate_manifest(files: &[FileEntry]) -> Result<(), SyncError> {
    let mut seen: HashMap<String, &str> = HashMap::with_capacity(files.len());
    for file in files {
        validate_path(&file.path)?;
        if let Some(other) = seen.insert(file.path.to_lowercase(), &file.path) {
            return Err(SyncError::CaseClash(other.to_owned(), file.path.clone()));
        }
        if file.hash.len() != 64 || !file.hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(SyncError::Decode(format!("bad hash for {}", file.path)));
        }
    }
    Ok(())
}

// ------------------------------------------------------------- PC side

#[derive(Debug, Default, Serialize, Deserialize)]
struct HashCache {
    files: HashMap<String, CachedHash>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedHash {
    size: u64,
    mtime_ns: u128,
    hash: String,
}

/// Files modified this recently are not cached: a write in the same clock
/// tick as the hash would go unnoticed.
const RACY_NS: u128 = 2_000_000_000;

fn mtime_ns(meta: &fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos())
}

/// What [`scan`] found.
#[derive(Debug)]
pub struct Scan {
    /// Sorted by path.
    pub files: Vec<FileEntry>,
    /// Files actually read and hashed (cache misses).
    pub hashed: usize,
    /// Symlinks and other non-files left out.
    pub skipped: Vec<String>,
}

/// Lists the project at `root` with hashes, using and updating the cache
/// at `cache_path`. Blocking.
pub fn scan(root: &Path, cache_path: &Path) -> Result<Scan, SyncError> {
    let mut cache: HashCache = fs::read(cache_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let exec_from_git = if cfg!(unix) {
        HashSet::new()
    } else {
        git_exec_paths(root)
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());

    let mut files = Vec::new();
    let mut skipped = Vec::new();
    let mut hashed = 0;
    let mut fresh = HashMap::new();
    for entry in walker(root).build() {
        let entry = entry.map_err(|e| SyncError::Walk(e.to_string()))?;
        if entry.depth() == 0 {
            continue;
        }
        let Some(kind) = entry.file_type() else {
            continue;
        };
        let path = relative(root, entry.path())?;
        if kind.is_dir() {
            continue;
        }
        if !kind.is_file() {
            skipped.push(path);
            continue;
        }
        let meta = entry
            .metadata()
            .map_err(|e| SyncError::Walk(e.to_string()))?;
        let (size, mtime) = (meta.len(), mtime_ns(&meta));
        let hash = match cache.files.get(&path) {
            Some(c) if c.size == size && c.mtime_ns == mtime && mtime != 0 => c.hash.clone(),
            _ => {
                hashed += 1;
                hash_file(entry.path())?
            }
        };
        if now.saturating_sub(mtime) > RACY_NS {
            fresh.insert(
                path.clone(),
                CachedHash {
                    size,
                    mtime_ns: mtime,
                    hash: hash.clone(),
                },
            );
        }
        let exec = is_executable(&meta) || exec_from_git.contains(&path);
        files.push(FileEntry {
            path,
            size,
            hash,
            exec,
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    validate_manifest(&files)?;

    cache.files = fresh;
    if let Some(dir) = cache_path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(bytes) = serde_json::to_vec(&cache) {
        // A lost cache only costs hashing time.
        let _ = fs::write(cache_path, bytes);
    }
    Ok(Scan {
        files,
        hashed,
        skipped,
    })
}

/// Settings borrowed from fd (docs/decisions/004-pairing-and-sync.md).
fn walker(root: &Path) -> ignore::WalkBuilder {
    let mut builder = ignore::WalkBuilder::new(root);
    builder
        .hidden(false)
        .git_ignore(true)
        .git_exclude(true)
        .git_global(false)
        .parents(true)
        .require_git(false)
        .follow_links(false)
        .add_custom_ignore_filename(IGNORE_FILE)
        .filter_entry(|entry| entry.file_name() != ".git");
    builder
}

fn relative(root: &Path, path: &Path) -> Result<String, SyncError> {
    let rel = path
        .strip_prefix(root)
        .map_err(|_| SyncError::UnsafePath(path.display().to_string()))?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    Ok(parts.join("/"))
}

fn hash_file(path: &Path) -> Result<String, SyncError> {
    let mut hasher = blake3::Hasher::new();
    let mut file = fs::File::open(path).map_err(io_err(path))?;
    io::copy(&mut file, &mut hasher).map_err(io_err(path))?;
    Ok(hasher.finalize().to_hex().to_string())
}

#[cfg(unix)]
fn is_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_meta: &fs::Metadata) -> bool {
    false
}

/// Paths git records as executable (mode 100755). Windows has no exec bit,
/// so this is where scripts get theirs.
fn git_exec_paths(root: &Path) -> HashSet<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-s", "-z"])
        .output();
    let Ok(output) = output else {
        return HashSet::new();
    };
    output
        .stdout
        .split(|b| *b == 0)
        .filter_map(|record| {
            let record = std::str::from_utf8(record).ok()?;
            let (meta, path) = record.split_once('\t')?;
            meta.starts_with("100755").then(|| path.to_owned())
        })
        .collect()
}

/// Compresses `files` (read from `root`, in order) as one zstd stream and
/// hands it to `send` in chunks. Returns the compressed size. Blocking.
pub fn encode_upload(
    root: &Path,
    files: &[&FileEntry],
    mut send: impl FnMut(Vec<u8>) -> io::Result<()>,
) -> Result<u64, SyncError> {
    let sink = ChunkSink {
        buf: Vec::with_capacity(READ_CHUNK),
        send: &mut send,
        total: 0,
    };
    let wire = |e: io::Error| SyncError::Io {
        path: PathBuf::from("<upload>"),
        source: e,
    };
    let mut encoder = zstd::stream::write::Encoder::new(sink, ZSTD_LEVEL).map_err(wire)?;
    let mut buf = vec![0u8; READ_CHUNK];
    for entry in files {
        let path = root.join(&entry.path);
        let mut file = fs::File::open(&path).map_err(io_err(&path))?;
        let mut left = entry.size;
        while left > 0 {
            let want = usize::try_from(left.min(READ_CHUNK as u64)).unwrap_or(READ_CHUNK);
            let n = file.read(&mut buf[..want]).map_err(io_err(&path))?;
            if n == 0 {
                return Err(SyncError::Changed(entry.path.clone()));
            }
            encoder.write_all(&buf[..n]).map_err(wire)?;
            left -= n as u64;
        }
        // Grown since the scan: the node would get a truncated file.
        if file.read(&mut buf[..1]).map_err(io_err(&path))? != 0 {
            return Err(SyncError::Changed(entry.path.clone()));
        }
    }
    let mut sink = encoder.finish().map_err(wire)?;
    sink.flush_chunk().map_err(wire)?;
    Ok(sink.total)
}

struct ChunkSink<'a, F: FnMut(Vec<u8>) -> io::Result<()>> {
    buf: Vec<u8>,
    send: &'a mut F,
    total: u64,
}

impl<F: FnMut(Vec<u8>) -> io::Result<()>> ChunkSink<'_, F> {
    fn flush_chunk(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let chunk = std::mem::replace(&mut self.buf, Vec::with_capacity(READ_CHUNK));
        self.total += chunk.len() as u64;
        (self.send)(chunk)
    }
}

impl<F: FnMut(Vec<u8>) -> io::Result<()>> Write for ChunkSink<'_, F> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= READ_CHUNK {
            self.flush_chunk()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// ----------------------------------------------------------- node side

/// The node's copies of synced projects, under one folder per peer.
#[derive(Debug, Clone)]
pub struct NodeStore {
    root: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SavedManifest {
    files: BTreeMap<String, SavedFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedFile {
    size: u64,
    hash: String,
    #[serde(default)]
    exec: bool,
}

/// A project's folders on the node.
#[derive(Debug, Clone)]
pub struct ProjectDirs {
    pub tree: PathBuf,
    /// The node's own files for the project: derived data, result bundles.
    pub work: PathBuf,
    staging: PathBuf,
    manifest: PathBuf,
}

/// Peer names and project ids become folder names.
fn safe_name(name: &str) -> Result<&str, SyncError> {
    let ok = !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if ok {
        Ok(name)
    } else {
        Err(SyncError::UnsafePath(name.to_owned()))
    }
}

/// Makes a peer's name (such as `node:Williams-PC`) safe as a folder name.
pub fn peer_folder(name: &str) -> String {
    let cleaned: String = name
        .trim_start_matches("node:")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "peer".to_owned()
    } else {
        cleaned
    }
}

impl NodeStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn dirs(&self, peer: &str, project: &str) -> Result<ProjectDirs, SyncError> {
        let base = self.root.join(safe_name(peer)?).join(safe_name(project)?);
        Ok(ProjectDirs {
            tree: base.join("tree"),
            work: base.join("build"),
            staging: base.join("staging"),
            manifest: base.join("manifest.json"),
        })
    }

    fn load(dirs: &ProjectDirs) -> SavedManifest {
        fs::read(&dirs.manifest)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Paths in `files` whose content the node does not have.
    pub fn missing(
        &self,
        peer: &str,
        project: &str,
        files: &[FileEntry],
    ) -> Result<Vec<String>, SyncError> {
        validate_manifest(files)?;
        let dirs = self.dirs(peer, project)?;
        let saved = Self::load(&dirs);
        Ok(files
            .iter()
            .filter(|f| {
                let same = saved
                    .files
                    .get(&f.path)
                    .is_some_and(|s| s.hash == f.hash && s.size == f.size);
                // Someone may have deleted it on the Mac.
                !same || !dirs.tree.join(&f.path).is_file()
            })
            .map(|f| f.path.clone())
            .collect())
    }

    /// Starts receiving `files`. Blocking.
    pub fn begin(
        &self,
        peer: &str,
        project: &str,
        files: Vec<FileEntry>,
    ) -> Result<Upload, SyncError> {
        validate_manifest(&files)?;
        let dirs = self.dirs(peer, project)?;
        // Leftovers from an interrupted upload.
        let _ = fs::remove_dir_all(&dirs.staging);
        fs::create_dir_all(&dirs.staging).map_err(io_err(&dirs.staging))?;
        let splitter = Splitter {
            staging: dirs.staging.clone(),
            files: files.into_iter().enumerate().collect(),
            current: None,
            done: Vec::new(),
        };
        let decoder = zstd::stream::write::Decoder::new(splitter)
            .map_err(|e| SyncError::Decode(e.to_string()))?;
        Ok(Upload {
            peer: peer.to_owned(),
            project: project.to_owned(),
            decoder,
        })
    }

    /// Makes the node's copy match `files`: moves staged files in, removes
    /// files the previous sync wrote that are gone now. Blocking.
    pub fn commit(
        &self,
        peer: &str,
        project: &str,
        upload: Option<Upload>,
        files: &[FileEntry],
    ) -> Result<(u32, Vec<String>, PathBuf), SyncError> {
        validate_manifest(files)?;
        let dirs = self.dirs(peer, project)?;
        let staged = match upload {
            Some(upload) => upload.finish()?,
            None => Vec::new(),
        };
        fs::create_dir_all(&dirs.tree).map_err(io_err(&dirs.tree))?;

        let mut written = 0;
        for (staged_path, entry) in &staged {
            let target = dirs.tree.join(&entry.path);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(io_err(parent))?;
            }
            fs::rename(staged_path, &target).map_err(io_err(&target))?;
            set_executable(&target, entry.exec)?;
            written += 1;
        }
        let _ = fs::remove_dir_all(&dirs.staging);

        let old = Self::load(&dirs);
        let keep: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
        let mut deleted = Vec::new();
        for path in old.files.keys().filter(|p| !keep.contains(p.as_str())) {
            let target = dirs.tree.join(path);
            match fs::remove_file(&target) {
                Ok(()) => {
                    deleted.push(path.clone());
                    remove_empty_parents(&dirs.tree, &target);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(io_err(&target)(e)),
            }
        }

        let mut saved = SavedManifest::default();
        for f in files {
            if !dirs.tree.join(&f.path).is_file() {
                return Err(SyncError::Missing(f.path.clone()));
            }
            saved.files.insert(
                f.path.clone(),
                SavedFile {
                    size: f.size,
                    hash: f.hash.clone(),
                    exec: f.exec,
                },
            );
        }
        let bytes = serde_json::to_vec(&saved).expect("manifest serializes");
        fs::write(&dirs.manifest, bytes).map_err(io_err(&dirs.manifest))?;
        Ok((written, deleted, dirs.tree))
    }
}

fn remove_empty_parents(tree: &Path, file: &Path) {
    let mut dir = file.parent();
    while let Some(d) = dir {
        if d == tree || fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

#[cfg(unix)]
fn set_executable(path: &Path, exec: bool) -> Result<(), SyncError> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if exec { 0o755 } else { 0o644 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(io_err(path))
}

#[cfg(not(unix))]
fn set_executable(_path: &Path, _exec: bool) -> Result<(), SyncError> {
    Ok(())
}

/// An upload in progress on the node.
pub struct Upload {
    peer: String,
    project: String,
    decoder: zstd::stream::write::Decoder<'static, Splitter>,
}

impl std::fmt::Debug for Upload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Upload")
            .field("peer", &self.peer)
            .field("project", &self.project)
            .finish_non_exhaustive()
    }
}

impl Upload {
    /// Whether this upload belongs to `peer`'s `project`.
    pub fn is_for(&self, peer: &str, project: &str) -> bool {
        self.peer == peer && self.project == project
    }

    /// Feeds one compressed chunk. Blocking.
    pub fn write(&mut self, chunk: &[u8]) -> Result<(), SyncError> {
        self.decoder.write_all(chunk).map_err(splitter_error)
    }

    /// Ends the stream; returns the staged files with their entries.
    fn finish(mut self) -> Result<Vec<(PathBuf, FileEntry)>, SyncError> {
        self.decoder.flush().map_err(splitter_error)?;
        let splitter = self.decoder.into_inner();
        splitter.finish()
    }
}

fn splitter_error(e: io::Error) -> SyncError {
    match e.into_inner() {
        Some(inner) => match inner.downcast::<SyncErrorBox>() {
            Ok(boxed) => boxed.0,
            Err(other) => SyncError::Decode(other.to_string()),
        },
        None => SyncError::Decode("corrupt upload".to_owned()),
    }
}

/// Carries a [`SyncError`] through `io::Write`.
#[derive(Debug)]
struct SyncErrorBox(SyncError);

impl std::fmt::Display for SyncErrorBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for SyncErrorBox {}

fn boxed(e: SyncError) -> io::Error {
    io::Error::other(SyncErrorBox(e))
}

/// Splits the decompressed stream into files by their sizes.
struct Splitter {
    staging: PathBuf,
    files: std::collections::VecDeque<(usize, FileEntry)>,
    current: Option<Receiving>,
    done: Vec<(PathBuf, FileEntry)>,
}

struct Receiving {
    entry: FileEntry,
    path: PathBuf,
    file: fs::File,
    hasher: blake3::Hasher,
    left: u64,
}

impl Splitter {
    fn open_next(&mut self) -> Result<bool, SyncError> {
        let Some((index, entry)) = self.files.pop_front() else {
            return Ok(false);
        };
        // Staged by position, so nested paths need no folders yet.
        let path = self.staging.join(index.to_string());
        let file = fs::File::create(&path).map_err(io_err(&path))?;
        let left = entry.size;
        self.current = Some(Receiving {
            entry,
            path,
            file,
            hasher: blake3::Hasher::new(),
            left,
        });
        Ok(true)
    }

    fn close_current(&mut self) -> Result<(), SyncError> {
        if let Some(r) = self.current.take() {
            if r.hasher.finalize().to_hex().as_str() != r.entry.hash {
                return Err(SyncError::HashMismatch(r.entry.path));
            }
            self.done.push((r.path, r.entry));
        }
        Ok(())
    }

    /// Opens files until one needs bytes; empty files complete at once.
    fn ready(&mut self) -> Result<bool, SyncError> {
        loop {
            match &self.current {
                Some(r) if r.left > 0 => return Ok(true),
                Some(_) => self.close_current()?,
                None => {
                    if !self.open_next()? {
                        return Ok(false);
                    }
                }
            }
        }
    }

    fn finish(mut self) -> Result<Vec<(PathBuf, FileEntry)>, SyncError> {
        if self.ready()? {
            let path = self.current.as_ref().map(|r| r.entry.path.clone());
            return Err(SyncError::Truncated(path.unwrap_or_default()));
        }
        Ok(self.done)
    }
}

impl Write for Splitter {
    fn write(&mut self, mut data: &[u8]) -> io::Result<usize> {
        let total = data.len();
        while !data.is_empty() {
            if !self.ready().map_err(boxed)? {
                return Err(boxed(SyncError::Overflow));
            }
            let r = self.current.as_mut().expect("ready opened a file");
            let n = usize::try_from(r.left.min(data.len() as u64)).unwrap_or(data.len());
            r.file
                .write_all(&data[..n])
                .map_err(|e| boxed(io_err(&r.path)(e)))?;
            r.hasher.update(&data[..n]);
            r.left -= n as u64;
            data = &data[n..];
        }
        Ok(total)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, text: &str) {
        let full = root.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }

    fn entry(path: &str, text: &str) -> FileEntry {
        FileEntry {
            path: path.into(),
            size: text.len() as u64,
            hash: blake3::hash(text.as_bytes()).to_hex().to_string(),
            exec: false,
        }
    }

    #[test]
    fn paths_must_stay_inside() {
        for ok in ["a", "Sources/App/View.swift", ".env.example", "a b/c"] {
            validate_path(ok).unwrap();
        }
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../b",
            "a/./b",
            "a//b",
            "a\\b",
            "C:/x",
            "a/",
        ] {
            assert!(validate_path(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn case_clashes_are_refused() {
        let files = [entry("Readme.md", "a"), entry("README.md", "b")];
        assert!(matches!(
            validate_manifest(&files),
            Err(SyncError::CaseClash(..))
        ));
    }

    #[test]
    fn scan_respects_ignore_rules_and_skips_git() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("proj");
        write(&root, ".gitignore", "build/\n*.log\n");
        write(&root, ".rigignore", "secret.txt\n");
        write(&root, "Sources/main.swift", "print(1)\n");
        write(&root, ".env.example", "A=1\n");
        write(&root, "build/out.o", "x");
        write(&root, "debug.log", "x");
        write(&root, "secret.txt", "x");
        write(&root, ".git/HEAD", "ref: refs/heads/main\n");
        let cache = dir.path().join("cache.json");

        let scan = scan(&root, &cache).unwrap();
        let paths: Vec<_> = scan.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                ".env.example",
                ".gitignore",
                ".rigignore",
                "Sources/main.swift"
            ]
        );
        assert_eq!(scan.hashed, 4);
        assert_eq!(scan.files[3].hash, entry("x", "print(1)\n").hash);
    }

    #[test]
    fn scan_rehashes_only_changed_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("proj");
        write(&root, "a.txt", "one");
        write(&root, "b.txt", "two");
        // Backdate the files so the cache trusts them.
        let old = SystemTime::now() - std::time::Duration::from_secs(60);
        for f in ["a.txt", "b.txt"] {
            fs::File::options()
                .write(true)
                .open(root.join(f))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let cache = dir.path().join("cache.json");
        assert_eq!(scan(&root, &cache).unwrap().hashed, 2);
        assert_eq!(scan(&root, &cache).unwrap().hashed, 0);
        write(&root, "b.txt", "two, edited");
        let again = scan(&root, &cache).unwrap();
        assert_eq!(again.hashed, 1);
        assert_eq!(again.files[1].hash, entry("b", "two, edited").hash);
    }

    fn roundtrip(files: &[(&str, &str)]) -> (NodeStore, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        for (p, t) in files {
            write(&src, p, t);
        }
        let entries: Vec<FileEntry> = files.iter().map(|(p, t)| entry(p, t)).collect();
        let store = NodeStore::new(dir.path().join("node"));
        let missing = store.missing("pc", "proj-1", &entries).unwrap();
        let send: Vec<&FileEntry> = entries
            .iter()
            .filter(|e| missing.contains(&e.path))
            .collect();
        let mut upload = store
            .begin("pc", "proj-1", send.iter().map(|e| (*e).clone()).collect())
            .unwrap();
        encode_upload(&src, &send, |chunk| {
            upload
                .write(&chunk)
                .map_err(|e| io::Error::other(e.to_string()))
        })
        .unwrap();
        store
            .commit("pc", "proj-1", Some(upload), &entries)
            .unwrap();
        (store, dir)
    }

    #[test]
    fn upload_and_commit_reproduce_the_files() {
        let big = "x".repeat(700_000);
        let files = [
            ("a.txt", "alpha"),
            ("empty", ""),
            ("dir/b.txt", "beta"),
            ("dir/big.bin", big.as_str()),
        ];
        let (store, _dir) = roundtrip(&files);
        let tree = store.dirs("pc", "proj-1").unwrap().tree;
        for (p, t) in files {
            assert_eq!(fs::read_to_string(tree.join(p)).unwrap(), t, "{p}");
        }
        let entries: Vec<FileEntry> = files.iter().map(|(p, t)| entry(p, t)).collect();
        assert!(store.missing("pc", "proj-1", &entries).unwrap().is_empty());
    }

    #[test]
    fn commit_deletes_only_files_it_synced() {
        let (store, _dir) = roundtrip(&[("keep.txt", "k"), ("gone/old.txt", "o")]);
        let tree = store.dirs("pc", "proj-1").unwrap().tree;
        write(&tree, ".build/cache", "made on the Mac");

        let files = [entry("keep.txt", "k")];
        let (written, deleted, _) = store.commit("pc", "proj-1", None, &files).unwrap();
        assert_eq!((written, deleted), (0, vec!["gone/old.txt".to_owned()]));
        assert!(!tree.join("gone").exists(), "empty folder removed");
        assert!(tree.join(".build/cache").exists());
    }

    #[test]
    fn wrong_content_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "src/a.txt", "real");
        let mut claimed = entry("a.txt", "real");
        claimed.hash = entry("a.txt", "fake").hash;
        let store = NodeStore::new(dir.path().join("node"));
        let mut upload = store.begin("pc", "p", vec![claimed.clone()]).unwrap();
        let src = dir.path().join("src");
        let result = encode_upload(&src, &[&claimed], |chunk| {
            upload
                .write(&chunk)
                .map_err(|e| io::Error::other(e.to_string()))
        });
        let commit = result.and_then(|_| store.commit("pc", "p", Some(upload), &[claimed]));
        assert!(commit.is_err());
    }

    #[test]
    fn project_ids_are_safe_folder_names() {
        let id = project_id(Path::new("/src/My App!"));
        assert!(id.starts_with("My-App--"), "{id}");
        safe_name(&id).unwrap();
        assert_eq!(peer_folder("node:Williams PC"), "Williams-PC");
    }
}
