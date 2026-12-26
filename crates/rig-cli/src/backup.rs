//! `rig backup` and `rig restore` (docs/decisions/026-self-hosting.md).

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use rig_core::{backup, config};

use crate::service::{Real, System};

/// Standard input or output, for `rig hub` and pipes.
const STDIO: &str = "-";

pub fn file_name() -> String {
    format!(
        "{}{}{}",
        backup::FILE_PREFIX,
        backup::stamp(backup::now()),
        backup::FILE_SUFFIX
    )
}

pub fn backup(output: Option<&Path>, config_path: Option<&Path>) -> anyhow::Result<()> {
    let home = config::rig_home()?;
    if !home.is_dir() {
        bail!("there is no rig home at {}", home.display());
    }
    let made = if output == Some(Path::new(STDIO)) {
        let out = BufWriter::new(io::stdout().lock());
        backup::write(&home, config_path, out)?
    } else {
        let file = output.map_or_else(|| PathBuf::from(file_name()), Path::to_owned);
        write_whole(&file, |out| {
            Ok(backup::write(&home, config_path, BufWriter::new(out))?)
        })?
    };
    // Not on standard output, which may be the backup.
    let mut say = io::stderr().lock();
    writeln!(
        say,
        "Backed up {} files ({} databases) of {}.",
        made.files,
        made.databases,
        home.display()
    )?;
    for skipped in &made.skipped {
        writeln!(say, "  left out, not a file: {}", skipped.display())?;
    }
    writeln!(
        say,
        "Not in it: {} (commit and push agents' work). It holds this machine's keys and \
         tokens: keep it private.",
        backup::LEFT_OUT.join(", ")
    )?;
    Ok(())
}

/// Lets `write` fill a new, private file, which only gets its name when it
/// is whole. Never replaces a file.
pub fn write_whole<T>(
    file: &Path,
    write: impl FnOnce(File) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    if file.symlink_metadata().is_ok() {
        bail!("{} exists already", file.display());
    }
    let mut part = file.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    crate::service::remove(&part)?;
    let out = backup::create_private_file(&part, false)?;
    let disk = out.try_clone()?;
    let finish = || -> anyhow::Result<T> {
        let made = write(out)?;
        disk.sync_all()?;
        drop(disk);
        std::fs::rename(&part, file)?;
        Ok(made)
    };
    match finish() {
        Ok(made) => {
            eprintln!("Wrote {}", file.display());
            Ok(made)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e.context(format!("no backup was written to {}", file.display())))
        }
    }
}

pub fn restore(file: &Path, port: u16) -> anyhow::Result<()> {
    if Real.port_answers(port) {
        bail!(
            "rigd is running on port {port}; stop it first (`rig service uninstall`, or Ctrl-C \
             in its terminal), as it would write over what is restored"
        );
    }
    let home = config::rig_home()?;
    let restored = if file == Path::new(STDIO) {
        backup::restore(io::stdin().lock(), &home)
    } else {
        let input = File::open(file).with_context(|| format!("cannot open {}", file.display()))?;
        backup::restore(input, &home)
    }
    .context("nothing was restored")?;
    println!(
        "Restored {} files to {}, from rig {}, made {} (UTC).",
        restored.files,
        home.display(),
        restored.manifest.rig,
        backup::stamp(restored.manifest.created)
    );
    if let Some(aside) = restored.aside {
        println!(
            "What was there before is in {}; delete it when all is well.",
            aside.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_file_is_whole_or_not_there() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.tar.zst");
        let failed = write_whole(&file, |mut out| -> anyhow::Result<()> {
            out.write_all(b"half")?;
            bail!("disk full")
        });
        assert!(format!("{:#}", failed.unwrap_err()).contains("disk full"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        write_whole(&file, |mut out| Ok(out.write_all(b"whole")?)).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"whole");
        assert!(write_whole(&file, |_| Ok(())).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"whole");
    }
}
