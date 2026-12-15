//! The CPU-drawn preview: for Macs whose GPU cannot show the simulator (on
//! a 2012 MacBook Pro's Intel HD 4000 its screen is black or garbled), the
//! app draws its own windows on the CPU and rig shows those frames.
//!
//! A small helper (`cpu_preview.m`) is built once with the user's own Xcode
//! and loaded into the Debug app through `simctl launch`
//! (`SIMCTL_CHILD_DYLD_INSERT_LIBRARIES`); the app's code is not changed.
//! It writes each changed frame to `<frames dir>/frame.png`, which
//! [`latest_frame`] reads in place of `simctl io screenshot` while the run
//! lasts. On with `node.cpu_preview` in the node's config.
//!
//! The paths and the build command are here, on every OS, so their tests
//! run everywhere; the build itself is macOS only.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The helper's source, built on the node.
pub const SOURCE: &str = include_str!("cpu_preview.m");

/// The file the helper writes, in the frames folder.
const FRAME: &str = "frame.png";

/// The helper's file name.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const HELPER: &str = "rigcpu.dylib";

/// A UDID as a folder name: letters, digits and dashes only.
fn folder_name(udid: &str) -> String {
    udid.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect()
}

/// Where the app on simulator `udid` writes its frames.
pub fn frames_dir(udid: &str) -> PathBuf {
    std::env::temp_dir()
        .join("rig-frames")
        .join(folder_name(udid))
}

/// The app's newest frame on simulator `udid`, while a run with the CPU-drawn
/// preview lasts: a PNG.
pub fn latest_frame(udid: &str) -> Option<Vec<u8>> {
    let image = std::fs::read(frames_dir(udid).join(FRAME)).ok()?;
    image.starts_with(b"\x89PNG\r\n\x1a\n").then_some(image)
}

/// A run's frames folder: emptied when made, and the frame removed when
/// dropped (the run ended), so screenshots go back to the simulator's.
#[derive(Debug)]
pub struct Frames(PathBuf);

impl Frames {
    pub fn new(udid: &str) -> Self {
        let dir = frames_dir(udid);
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::remove_file(dir.join(FRAME));
        Self(dir)
    }

    pub fn dir(&self) -> &Path {
        &self.0
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.join(FRAME));
    }
}

/// What `simctl launch` passes on to the app (`SIMCTL_CHILD_` is removed).
pub fn launch_env(helper: &Path, frames: &Path) -> [(&'static str, OsString); 2] {
    [
        (
            "SIMCTL_CHILD_DYLD_INSERT_LIBRARIES",
            helper.as_os_str().to_owned(),
        ),
        ("SIMCTL_CHILD_RIG_FRAMES_DIR", frames.as_os_str().to_owned()),
    ]
}

/// FNV-1a: names the helper's folder after its source, so a changed
/// source is built again and an old helper is never loaded.
fn source_hash() -> u64 {
    SOURCE.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The folder holding this source's helper.
pub fn helper_dir() -> PathBuf {
    std::env::temp_dir()
        .join("rig-cpu-preview")
        .join(format!("{:016x}", source_hash()))
}

/// `xcrun` arguments that build the helper from `source` into `out`, for
/// simulators on Intel and Apple silicon Macs.
pub fn build_args(source: &Path, out: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "--sdk",
        "iphonesimulator",
        "clang",
        "-dynamiclib",
        "-fobjc-arc",
        "-O2",
        "-arch",
        "x86_64",
        "-arch",
        "arm64",
        "-mios-simulator-version-min=15.0",
        "-framework",
        "UIKit",
        "-framework",
        "QuartzCore",
        "-framework",
        "CoreGraphics",
        "-o",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    args.push(out.as_os_str().to_owned());
    args.push(source.as_os_str().to_owned());
    args
}

/// The helper, built on first use with the user's Xcode.
#[cfg(target_os = "macos")]
pub async fn ensure_helper() -> Result<PathBuf, crate::AppleError> {
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::limit::{limits, output};

    static BUILDS: AtomicU64 = AtomicU64::new(0);

    let dir = helper_dir();
    let helper = dir.join(HELPER);
    if helper.is_file() {
        return Ok(helper);
    }
    std::fs::create_dir_all(&dir)?;
    // Each build its own files, renamed into place: the Duo's two launches
    // may build at the same time.
    let n = BUILDS.fetch_add(1, Ordering::Relaxed);
    let tag = format!("{}-{n}", std::process::id());
    let source = dir.join(format!("cpu_preview-{tag}.m"));
    let out = dir.join(format!("{HELPER}.{tag}.tmp"));
    std::fs::write(&source, SOURCE)?;
    let mut command = tokio::process::Command::new("xcrun");
    command.args(build_args(&source, &out));
    let built = output(command, "clang", None, limits::COMPILE).await;
    let _ = std::fs::remove_file(&source);
    if let Err(e) = built {
        let _ = std::fs::remove_file(&out);
        return Err(e);
    }
    std::fs::rename(&out, &helper)?;
    Ok(helper)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_live_as_long_as_the_run() {
        let udid = format!("TEST-{}-FRAMES", std::process::id());
        let dir = frames_dir(&udid);
        std::fs::create_dir_all(&dir).unwrap();
        // A frame left over from an earlier run is not shown.
        std::fs::write(dir.join(FRAME), b"\x89PNG\r\n\x1a\nold").unwrap();
        let frames = Frames::new(&udid);
        assert_eq!(latest_frame(&udid), None);

        std::fs::write(frames.dir().join(FRAME), b"\x89PNG\r\n\x1a\nnew").unwrap();
        assert_eq!(latest_frame(&udid).unwrap(), b"\x89PNG\r\n\x1a\nnew");
        drop(frames);
        assert_eq!(latest_frame(&udid), None, "the run ended");

        // Not a PNG (a half-written file, say): no frame.
        std::fs::write(dir.join(FRAME), b"garbage").unwrap();
        assert_eq!(latest_frame(&udid), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_udid_is_only_ever_one_folder() {
        assert!(frames_dir("A1B2-C3").ends_with("A1B2-C3"));
        assert!(frames_dir("../../etc").ends_with("etc"));
        assert_eq!(folder_name("../x/y"), "xy");
    }

    #[test]
    fn the_app_gets_the_helper_and_the_folder() {
        let env = launch_env(Path::new("/h/rigcpu.dylib"), Path::new("/f/UDID"));
        assert_eq!(env[0].0, "SIMCTL_CHILD_DYLD_INSERT_LIBRARIES");
        assert_eq!(env[0].1, OsString::from("/h/rigcpu.dylib"));
        assert_eq!(env[1].0, "SIMCTL_CHILD_RIG_FRAMES_DIR");
        assert_eq!(env[1].1, OsString::from("/f/UDID"));
    }

    #[test]
    fn the_helper_is_built_for_the_simulator_with_its_frameworks() {
        let args: Vec<String> = build_args(Path::new("in.m"), Path::new("out.dylib"))
            .into_iter()
            .map(|a| a.into_string().unwrap())
            .collect();
        let line = args.join(" ");
        assert!(
            line.starts_with("--sdk iphonesimulator clang -dynamiclib"),
            "{line}"
        );
        for framework in ["UIKit", "QuartzCore", "CoreGraphics"] {
            assert!(line.contains(&format!("-framework {framework}")), "{line}");
        }
        assert!(line.contains("-arch x86_64 -arch arm64"), "{line}");
        assert!(line.ends_with("-o out.dylib in.m"), "{line}");
    }

    #[test]
    fn the_helper_folder_follows_the_source() {
        assert_eq!(helper_dir(), helper_dir());
        assert!(
            helper_dir()
                .to_string_lossy()
                .contains(&format!("{:016x}", source_hash()))
        );
        assert!(SOURCE.contains("RIG_FRAMES_DIR"));
        assert!(SOURCE.contains("renderInContext"));
    }
}
