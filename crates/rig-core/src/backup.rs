//! Backing up and restoring a rig home (docs/decisions/029-self-hosting.md).
//!
//! A backup is a `.tar.zst` with a manifest first. It can be made while rigd
//! runs: SQLite databases are copied through SQLite, so what is still in the
//! write-ahead log is in the copy, and a half-written page is not.
//!
//! Left out, because it is large and made again or tied to one machine:
//! agents' worktrees, other machines' synced copies, logs and copies of rigd.
//! Also the members' own sign-ins to agents: they sign in again.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};

use crate::config::CONFIG_FILE;

const MANIFEST: &str = "rig-backup.json";
const FORMAT: u32 = 1;

/// Folders in the rig home that are not in a backup. Restoring leaves them.
pub const LEFT_OUT: &[&str] = &["worktrees", "sync", "logs", "bin", "chat-logins"];

/// Where restoring puts what it replaces, with the time after it.
const ASIDE: &str = "before-restore-";
/// Working folders of this module, which a crash can leave behind.
const WORKING: &str = ".rig-backup-";
/// The CLI's default file name starts and ends so; a backup made inside the
/// rig home is not in the next one.
pub const FILE_PREFIX: &str = "rig-backup-";
pub const FILE_SUFFIX: &str = ".tar.zst";

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("cannot write the backup: {0}")]
    Write(io::Error),
    #[error("the backup is damaged or cut short: {0}")]
    Damaged(io::Error),
    #[error("{path}: {source}")]
    Database {
        path: PathBuf,
        source: rusqlite::Error,
    },
    #[error("the database {0} is damaged")]
    BadDatabase(PathBuf),
    #[error("this is not a rig backup")]
    NotABackup,
    #[error("the backup was made by a newer rig ({0}); upgrade rig first")]
    Newer(String),
    #[error("the backup holds something rig never puts in one: {0}")]
    Unexpected(String),
}

type Result<T, E = BackupError> = std::result::Result<T, E>;

fn at(path: &Path) -> impl FnOnce(io::Error) -> BackupError + '_ {
    move |source| BackupError::Io {
        path: path.to_owned(),
        source,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    /// The version of rig that made it.
    pub rig: String,
    /// Seconds since 1970.
    pub created: u64,
}

/// What a backup holds.
#[derive(Debug, Default)]
pub struct Made {
    pub files: usize,
    pub databases: usize,
    /// Links and other things that are not plain files.
    pub skipped: Vec<PathBuf>,
}

/// What restoring did.
#[derive(Debug)]
pub struct Restored {
    pub manifest: Manifest,
    pub files: usize,
    /// Where the rig home's former contents are, if it had any.
    pub aside: Option<PathBuf>,
}

/// Seconds since 1970.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.as_secs())
}

/// `20261226-094500`, in UTC.
pub fn stamp(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Howard Hinnant's civil_from_days, for days since 1970.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// Whether a backup leaves out, and restoring leaves alone, this entry of
/// the rig home.
fn stays(name: &str) -> bool {
    LEFT_OUT.contains(&name)
        || name.starts_with(ASIDE)
        || name.starts_with(WORKING)
        || (name.starts_with(FILE_PREFIX) && name.contains(FILE_SUFFIX))
}

fn working_folder(home: &Path) -> Result<tempfile::TempDir> {
    // In the rig home: private, and on the same disk.
    tempfile::Builder::new()
        .prefix(WORKING)
        .tempdir_in(home)
        .map_err(at(home))
}

/// Writes a backup of `home` to `out`. `config` is the config file in use
/// when it is not the one in `home`.
pub fn write(home: &Path, config: Option<&Path>, out: impl Write) -> Result<Made> {
    let copies = working_folder(home)?;
    let mut encoder = zstd::Encoder::new(out, 0).map_err(BackupError::Write)?;
    // So that restoring notices a changed byte.
    encoder.include_checksum(true).map_err(BackupError::Write)?;
    let mut writer = Writer {
        tar: tar::Builder::new(encoder),
        copies: copies.path(),
        made: Made::default(),
    };
    let manifest = Manifest {
        format: FORMAT,
        rig: env!("CARGO_PKG_VERSION").to_owned(),
        created: now(),
    };
    let text = serde_json::to_vec_pretty(&manifest).expect("plain data");
    writer.bytes(Path::new(MANIFEST), &text, 0o600)?;
    if let Some(config) = config {
        let text = fs::read(config).map_err(at(config))?;
        writer.bytes(Path::new(CONFIG_FILE), &text, 0o600)?;
        writer.made.files += 1;
    }
    for name in names(home)? {
        let own_config = config.is_some() && name == CONFIG_FILE;
        if !own_config && !name.to_str().is_some_and(stays) {
            writer.add(&home.join(&name), Path::new(&name))?;
        }
    }
    let Writer { tar, made, .. } = writer;
    tar.into_inner()
        .and_then(zstd::Encoder::finish)
        .and_then(|mut out| out.flush())
        .map_err(BackupError::Write)?;
    Ok(made)
}

/// The names in a folder, sorted.
fn names(dir: &Path) -> Result<Vec<std::ffi::OsString>> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .and_then(|entries| {
            entries
                .map(|e| e.map(|e| e.file_name()))
                .collect::<io::Result<_>>()
        })
        .map_err(at(dir))?;
    names.sort();
    Ok(names)
}

struct Writer<'a, W: Write> {
    tar: tar::Builder<zstd::Encoder<'static, W>>,
    /// Where databases are copied to first.
    copies: &'a Path,
    made: Made,
}

impl<W: Write> Writer<'_, W> {
    fn add(&mut self, path: &Path, name: &Path) -> Result<()> {
        let kind = match fs::symlink_metadata(path) {
            Ok(meta) => meta.file_type(),
            // rigd deleted it meanwhile.
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(at(path)(e)),
        };
        if kind.is_dir() {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Directory);
            header.set_mode(0o700);
            header.set_size(0);
            self.tar
                .append_data(&mut header, name, io::empty())
                .map_err(BackupError::Write)?;
            for child in names(path)? {
                self.add(&path.join(&child), &name.join(&child))?;
            }
            return Ok(());
        }
        if !kind.is_file() {
            self.made.skipped.push(name.to_owned());
            return Ok(());
        }
        if belongs_to_a_database(path) {
            return Ok(());
        }
        if is_database(path) {
            let copy = self.copies.join("copy.db");
            copy_database(path, &copy)?;
            let mut file = File::open(&copy).map_err(at(&copy))?;
            let size = file.metadata().map_err(at(&copy))?.len();
            self.entry(name, &mut file, size, 0o600)?;
            drop(file);
            fs::remove_file(&copy).map_err(at(&copy))?;
            self.made.databases += 1;
        } else {
            // Whole, so its size is right even when it grows meanwhile.
            let bytes = match fs::read(path) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(at(path)(e)),
            };
            self.bytes(name, &bytes, mode(path))?;
        }
        self.made.files += 1;
        Ok(())
    }

    fn bytes(&mut self, name: &Path, bytes: &[u8], mode: u32) -> Result<()> {
        self.entry(name, bytes, bytes.len() as u64, mode)
    }

    fn entry(&mut self, name: &Path, data: impl Read, size: u64, mode: u32) -> Result<()> {
        let mut header = tar::Header::new_gnu();
        header.set_mode(mode);
        header.set_size(size);
        header.set_mtime(now());
        self.tar
            .append_data(&mut header, name, data)
            .map_err(BackupError::Write)
    }
}

/// Only the owner's rights are kept.
#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path).map_or(0, |m| m.permissions().mode());
    0o600 | (mode & 0o100)
}

#[cfg(not(unix))]
fn mode(_path: &Path) -> u32 {
    0o600
}

fn is_database(path: &Path) -> bool {
    let mut start = [0u8; 16];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut start))
        .is_ok_and(|()| &start == b"SQLite format 3\0")
}

/// A database's `-wal`, `-shm` or `-journal`: its contents are in the copy,
/// and next to another database it would damage that one.
fn belongs_to_a_database(path: &Path) -> bool {
    path.to_str().is_some_and(|path| {
        ["-wal", "-shm", "-journal"]
            .iter()
            .filter_map(|end| path.strip_suffix(end))
            .any(|database| is_database(Path::new(database)))
    })
}

fn copy_database(from: &Path, to: &Path) -> Result<()> {
    let in_from = |source| BackupError::Database {
        path: from.to_owned(),
        source,
    };
    // Not read-only: SQLite may have to recover the log of a rigd that died.
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let source = Connection::open_with_flags(from, flags).map_err(in_from)?;
    source
        .busy_timeout(std::time::Duration::from_secs(30))
        .map_err(in_from)?;
    let mut copy = Connection::open(to).map_err(in_from)?;
    {
        let backup = rusqlite::backup::Backup::new(&source, &mut copy).map_err(in_from)?;
        // In small steps a busy database would start it over again and
        // again. One step reads one moment, and in WAL mode stops no writer.
        backup
            .run_to_completion(i32::MAX, std::time::Duration::from_millis(100), None)
            .map_err(in_from)?;
    }
    // One file, with nothing beside it. rigd turns WAL on again.
    copy.query_row("PRAGMA journal_mode = DELETE", [], |_| Ok(()))
        .map_err(in_from)?;
    check_database(&copy, from)
}

fn check_database(database: &Connection, path: &Path) -> Result<()> {
    let verdict: String = database
        .query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))
        .map_err(|source| BackupError::Database {
            path: path.to_owned(),
            source,
        })?;
    if verdict == "ok" {
        Ok(())
    } else {
        Err(BackupError::BadDatabase(path.to_owned()))
    }
}

/// Puts a backup into `home`; rigd must not run. Everything is unpacked and
/// checked first. What a backup would have held of the present contents then
/// moves to a folder in `home`; nothing is deleted.
pub fn restore(input: impl Read, home: &Path) -> Result<Restored> {
    create_private_dir(home)?;
    let staging = working_folder(home)?;
    let (manifest, files) = unpack(input, staging.path())?;

    let aside = home.join(format!("{ASIDE}{}", stamp(now())));
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut swap = || -> Result<()> {
        for name in names(home)? {
            if name.to_str().is_some_and(stays) {
                continue;
            }
            create_private_dir(&aside)?;
            let (from, to) = (home.join(&name), aside.join(&name));
            fs::rename(&from, &to).map_err(at(&from))?;
            moved.push((from, to));
        }
        for name in names(staging.path())? {
            let (from, to) = (staging.path().join(&name), home.join(&name));
            fs::rename(&from, &to).map_err(at(&to))?;
            moved.push((from, to));
        }
        Ok(())
    };
    let swapped = swap();
    if let Err(e) = swapped {
        for (from, to) in moved.iter().rev() {
            if let Err(e) = fs::rename(to, from) {
                tracing::error!("cannot move {} back: {e}", to.display());
            }
        }
        return Err(e);
    }
    Ok(Restored {
        manifest,
        files,
        aside: aside.exists().then_some(aside),
    })
}

fn unpack(input: impl Read, to: &Path) -> Result<(Manifest, usize)> {
    let decoder = zstd::Decoder::new(input).map_err(BackupError::Damaged)?;
    let mut archive = tar::Archive::new(decoder);
    let mut manifest: Option<Manifest> = None;
    let mut files = 0;
    let mut databases = Vec::new();
    for entry in archive.entries().map_err(BackupError::Damaged)? {
        let mut entry = match entry {
            Ok(entry) => entry,
            // Some other file, compressed or not.
            Err(_) if manifest.is_none() => return Err(BackupError::NotABackup),
            Err(e) => return Err(BackupError::Damaged(e)),
        };
        let name = entry.path().map_err(BackupError::Damaged)?.into_owned();
        if manifest.is_none() {
            manifest = Some(read_manifest(&name, &mut entry)?);
            continue;
        }
        let unexpected = || BackupError::Unexpected(name.display().to_string());
        let mut parts = name.components();
        let top = match parts.next() {
            Some(Component::Normal(top)) => top.to_str(),
            _ => return Err(unexpected()),
        };
        if top.is_some_and(stays) || !parts.all(|c| matches!(c, Component::Normal(_))) {
            return Err(unexpected());
        }
        let path = to.join(&name);
        match entry.header().entry_type() {
            tar::EntryType::Directory => create_private_dir(&path)?,
            tar::EntryType::Regular => {
                if let Some(dir) = path.parent() {
                    create_private_dir(dir)?;
                }
                let executable = entry.header().mode().is_ok_and(|m| m & 0o100 != 0);
                let mut file = create_private_file(&path, executable)?;
                io::copy(&mut entry, &mut file).map_err(BackupError::Damaged)?;
                file.sync_all().map_err(at(&path))?;
                files += 1;
                if is_database(&path) {
                    databases.push(path);
                }
            }
            _ => return Err(unexpected()),
        }
    }
    // To the very end, where the checksum is.
    io::copy(&mut archive.into_inner(), &mut io::sink()).map_err(BackupError::Damaged)?;
    let manifest = manifest.ok_or(BackupError::NotABackup)?;
    for path in databases {
        let database = Connection::open(&path).map_err(|source| BackupError::Database {
            path: path.clone(),
            source,
        })?;
        check_database(&database, &path)?;
    }
    Ok((manifest, files))
}

fn read_manifest(name: &Path, entry: &mut impl Read) -> Result<Manifest> {
    if name != Path::new(MANIFEST) {
        return Err(BackupError::NotABackup);
    }
    let mut text = String::new();
    entry
        .take(64 * 1024)
        .read_to_string(&mut text)
        .map_err(BackupError::Damaged)?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| BackupError::NotABackup)?;
    // Before the rest: a newer format may look different.
    if value["format"].as_u64() > Some(FORMAT.into()) {
        let rig = value["rig"].as_str().unwrap_or("unknown version");
        return Err(BackupError::Newer(rig.to_owned()));
    }
    serde_json::from_value(value).map_err(|_| BackupError::NotABackup)
}

fn create_private_dir(dir: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).map_err(at(dir))
}

/// Creates a file that only the user can read; fails when there is one.
pub fn create_private_file(path: &Path, executable: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, if executable { 0o700 } else { 0o600 });
    #[cfg(not(unix))]
    let _ = executable;
    options.open(path).map_err(at(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rig home with one of everything.
    fn home(dir: &Path) -> PathBuf {
        let home = dir.join("José 日本").join(".rig");
        fs::create_dir_all(home.join("tls")).unwrap();
        for (name, text) in [
            ("config.toml", "[log]\nlevel = \"debug\"\n"),
            ("tokens.toml", "tokens"),
            ("tls/key.der", "key"),
            ("rig-backup-20260101-000000.tar.zst", "older"),
            ("rig-backup-20260101-000001.tar.zst.part", "cut short"),
        ] {
            fs::write(home.join(name), text).unwrap();
        }
        for name in LEFT_OUT {
            fs::create_dir(home.join(name)).unwrap();
            fs::write(home.join(name).join("big"), "big").unwrap();
        }
        home
    }

    /// A hub's database, open, with a row that is only in its log.
    fn database(home: &Path) -> Connection {
        let database = Connection::open(home.join("hub.db")).unwrap();
        database
            .execute_batch(
                "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
                 CREATE TABLE members (name TEXT); INSERT INTO members VALUES ('Ana');",
            )
            .unwrap();
        assert!(fs::metadata(home.join("hub.db-wal")).unwrap().len() > 0);
        database
    }

    fn members(home: &Path) -> Vec<String> {
        let database = Connection::open(home.join("hub.db")).unwrap();
        let mut query = database.prepare("SELECT name FROM members").unwrap();
        let rows = query.query_map([], |row| row.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    }

    fn backup(home: &Path) -> Vec<u8> {
        let mut out = Vec::new();
        write(home, None, &mut out).unwrap();
        out
    }

    #[test]
    fn a_backup_of_a_running_hub_holds_what_is_only_in_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let home = home(dir.path());
        let open = database(&home);
        // A writer in the middle of something is not waited for or included.
        open.execute_batch("BEGIN IMMEDIATE; INSERT INTO members VALUES ('Half');")
            .unwrap();
        let mut out = Vec::new();
        let made = write(&home, None, &mut out).unwrap();
        assert_eq!((made.files, made.databases), (4, 1));
        open.execute_batch("COMMIT").unwrap();

        let new = dir.path().join("new");
        let restored = restore(out.as_slice(), &new).unwrap();
        assert_eq!(restored.files, 4);
        assert_eq!(restored.aside, None);
        assert_eq!(restored.manifest.rig, env!("CARGO_PKG_VERSION"));
        assert_eq!(members(&new), ["Ana"]);
        assert_eq!(fs::read_to_string(new.join("tls/key.der")).unwrap(), "key");
        let left: Vec<_> = names(&new).unwrap();
        assert_eq!(left, ["config.toml", "hub.db", "tls", "tokens.toml"]);
    }

    #[test]
    fn restoring_moves_the_old_contents_aside_with_the_old_log() {
        let dir = tempfile::tempdir().unwrap();
        let home = home(dir.path());
        let open = database(&home);
        let backup = backup(&home);
        open.execute_batch("INSERT INTO members VALUES ('Later');")
            .unwrap();
        fs::write(home.join("projects.toml"), "later").unwrap();
        // As after a rigd that was killed: the log stays beside it.
        let (db, wal) = (home.join("hub.db"), home.join("hub.db-wal"));
        let kept = (fs::read(&db).unwrap(), fs::read(&wal).unwrap());
        drop(open);
        fs::write(&db, kept.0).unwrap();
        fs::write(&wal, kept.1).unwrap();

        let aside = restore(backup.as_slice(), &home).unwrap().aside.unwrap();
        assert_eq!(members(&home), ["Ana"]);
        assert_eq!(members(&aside), ["Ana", "Later"]);
        assert!(!home.join("projects.toml").exists());
        assert!(home.join("worktrees").join("big").is_file());
        assert!(home.join("rig-backup-20260101-000000.tar.zst").is_file());
    }

    #[test]
    fn a_damaged_backup_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let home = home(dir.path());
        let good = backup(&home);
        let before = names(&home).unwrap();
        let mut flipped = good.clone();
        let middle = flipped.len() / 2;
        flipped[middle] ^= 1;
        for bad in [&good[..good.len() - 1], &good[..good.len() / 2], &flipped] {
            assert!(restore(bad, &home).is_err());
        }
        assert!(matches!(
            restore(&b"hello"[..], &home),
            Err(BackupError::NotABackup | BackupError::Damaged(_))
        ));
        assert_eq!(names(&home).unwrap(), before);
    }

    /// An archive made by hand.
    fn archive(entries: &[(&str, &str, tar::EntryType)]) -> Vec<u8> {
        let mut tar = tar::Builder::new(zstd::Encoder::new(Vec::new(), 0).unwrap());
        for (name, text, kind) in entries {
            let mut header = tar::Header::new_gnu();
            // Written directly, as `append_data` refuses `..`.
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_entry_type(*kind);
            header.set_size(text.len() as u64);
            header.set_mode(0o600);
            header.set_cksum();
            tar.append(&header, text.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn archives_that_reach_outside_are_refused() {
        use tar::EntryType::{Regular, Symlink};
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let manifest = (
            MANIFEST,
            r#"{"format":1,"rig":"0.1.0","created":0}"#,
            Regular,
        );
        for bad in [
            ("../evil", "x", Regular),
            ("/evil", "x", Regular),
            ("a/../../evil", "x", Regular),
            ("link", "", Symlink),
            ("worktrees/a", "x", Regular),
        ] {
            let result = restore(archive(&[manifest, bad]).as_slice(), &home);
            assert!(
                matches!(result, Err(BackupError::Unexpected(_))),
                "{bad:?}: {result:?}"
            );
        }
        assert!(names(&home).unwrap().is_empty());
        assert!(!dir.path().join("evil").exists());
        let newer = (MANIFEST, r#"{"format":2,"rig":"9.0.0"}"#, Regular);
        assert!(matches!(
            restore(archive(&[newer]).as_slice(), &home),
            Err(BackupError::Newer(v)) if v == "9.0.0"
        ));
        let other = archive(&[("photo", "x", Regular)]);
        assert!(matches!(
            restore(other.as_slice(), &home),
            Err(BackupError::NotABackup)
        ));
    }

    #[test]
    fn the_config_in_use_is_the_one_backed_up() {
        let dir = tempfile::tempdir().unwrap();
        let home = home(dir.path());
        let config = dir.path().join("other.toml");
        fs::write(&config, "# in use").unwrap();
        let mut out = Vec::new();
        write(&home, Some(&config), &mut out).unwrap();
        let new = dir.path().join("new");
        restore(out.as_slice(), &new).unwrap();
        let text = fs::read_to_string(new.join(CONFIG_FILE)).unwrap();
        assert_eq!(text, "# in use");
    }

    #[test]
    fn times_read_as_dates() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(951_782_399), "20000228-235959");
        assert_eq!(stamp(951_782_400), "20000229-000000");
        assert_eq!(stamp(1_798_278_300), "20261226-094500");
    }

    #[cfg(unix)]
    #[test]
    fn restored_files_are_private_and_links_are_not_followed() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let home = home(dir.path());
        symlink("/etc/passwd", home.join("link")).unwrap();
        let mut out = Vec::new();
        let made = write(&home, None, &mut out).unwrap();
        assert_eq!(made.skipped, [Path::new("link")]);
        let new = dir.path().join("new");
        restore(out.as_slice(), &new).unwrap();
        let mode = |p: &str| fs::metadata(new.join(p)).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(""), mode("tls")), (0o700, 0o700));
        assert_eq!(mode("tokens.toml"), 0o600);
    }
}
