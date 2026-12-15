//! rig's in-app helper (`helper.m`): a small library built once with the
//! user's own Xcode and loaded into the Debug app through `simctl launch`
//! (`SIMCTL_CHILD_DYLD_INSERT_LIBRARIES`); the app's code is not changed.
//! Each run gets a folder ([`RunDir`]) where the helper writes:
//!
//! - `frame.png`, with the CPU-drawn preview on (`node.cpu_preview`): for
//!   Macs whose GPU cannot show the simulator (on a 2012 MacBook Pro's
//!   Intel HD 4000 its screen is black), the app draws its own windows on
//!   the CPU, and [`latest_frame`] reads them in place of `simctl io
//!   screenshot` while the run lasts (decision 013).
//! - `control.json`, with UI control on (`node.ui_control`, the default):
//!   the port of the helper's server, which reports the app's
//!   accessibility elements and acts on them ([`crate::ui`], decision 014).
//!
//! The paths, the environment and the build command are here, on every OS,
//! so their tests run everywhere; the build itself is macOS only.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The helper's source, built on the node.
pub const SOURCE: &str = include_str!("helper.m");

/// The CPU-drawn frame, in the run's folder.
const FRAME: &str = "frame.png";
/// The helper's server's port, in the run's folder.
pub(crate) const CONTROL: &str = "control.json";

/// The helper's file name.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const HELPER: &str = "righelper.dylib";

/// A UDID as a folder name: letters, digits and dashes only.
fn folder_name(udid: &str) -> String {
    udid.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect()
}

/// The folder of the run on simulator `udid`.
pub fn run_dir(udid: &str) -> PathBuf {
    std::env::temp_dir()
        .join("rig-frames")
        .join(folder_name(udid))
}

/// The app's newest frame on simulator `udid`, while a run with the CPU-drawn
/// preview lasts: a PNG.
pub fn latest_frame(udid: &str) -> Option<Vec<u8>> {
    let image = std::fs::read(run_dir(udid).join(FRAME)).ok()?;
    image.starts_with(b"\x89PNG\r\n\x1a\n").then_some(image)
}

/// The UI control token of the run on each simulator.
static TOKENS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

fn tokens<T>(f: impl FnOnce(&mut HashMap<String, String>) -> T) -> T {
    let mut guard = TOKENS.lock().unwrap_or_else(|p| p.into_inner());
    f(guard.get_or_insert_with(HashMap::new))
}

/// The token the app on simulator `udid` expects, while its run lasts.
pub(crate) fn control_token(udid: &str) -> Option<String> {
    tokens(|t| t.get(&folder_name(udid)).cloned())
}

/// What a run asks of the helper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Features {
    /// Draw frames on the CPU.
    pub frames: bool,
    /// Serve UI control.
    pub control: bool,
}

impl Features {
    pub fn any(self) -> bool {
        self.frames || self.control
    }
}

/// A run's folder: emptied when made, and emptied again when dropped (the
/// run ended), so screenshots go back to the simulator's and UI calls say
/// no app is running.
#[derive(Debug)]
pub struct RunDir {
    dir: PathBuf,
    key: String,
    token: Option<String>,
}

impl RunDir {
    pub fn new(udid: &str, features: Features) -> std::io::Result<Self> {
        let dir = run_dir(udid);
        std::fs::create_dir_all(&dir)?;
        clear(&dir);
        let key = folder_name(udid);
        let token = if features.control {
            let token = new_token()?;
            tokens(|t| t.insert(key.clone(), token.clone()));
            Some(token)
        } else {
            None
        };
        Ok(Self { dir, key, token })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// What `simctl launch` passes on to the app (`SIMCTL_CHILD_` is
    /// removed), loading `helper` with these features.
    pub fn launch_env(&self, helper: &Path, features: Features) -> Vec<(&'static str, OsString)> {
        let mut env = vec![
            (
                "SIMCTL_CHILD_DYLD_INSERT_LIBRARIES",
                helper.as_os_str().to_owned(),
            ),
            ("SIMCTL_CHILD_RIG_DIR", self.dir.as_os_str().to_owned()),
        ];
        if features.frames {
            env.push(("SIMCTL_CHILD_RIG_FRAMES", "1".into()));
        }
        if let (true, Some(token)) = (features.control, &self.token) {
            env.push(("SIMCTL_CHILD_RIG_CONTROL_TOKEN", token.into()));
        }
        env
    }
}

impl Drop for RunDir {
    fn drop(&mut self) {
        clear(&self.dir);
        if let Some(mine) = &self.token {
            // A newer run on the same simulator keeps its own.
            tokens(|t| {
                if t.get(&self.key) == Some(mine) {
                    t.remove(&self.key);
                }
            });
        }
    }
}

fn clear(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(FRAME));
    let _ = std::fs::remove_file(dir.join(CONTROL));
}

fn new_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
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
        .join("rig-helper")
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
    let source = dir.join(format!("helper-{tag}.m"));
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

    const BOTH: Features = Features {
        frames: true,
        control: true,
    };

    #[test]
    fn frames_live_as_long_as_the_run() {
        let udid = format!("TEST-{}-FRAMES", std::process::id());
        let dir = run_dir(&udid);
        std::fs::create_dir_all(&dir).unwrap();
        // A frame left over from an earlier run is not shown.
        std::fs::write(dir.join(FRAME), b"\x89PNG\r\n\x1a\nold").unwrap();
        std::fs::write(dir.join(CONTROL), b"{\"port\":1}").unwrap();
        let run = RunDir::new(&udid, BOTH).unwrap();
        assert_eq!(latest_frame(&udid), None);
        assert!(!dir.join(CONTROL).exists());

        std::fs::write(run.dir().join(FRAME), b"\x89PNG\r\n\x1a\nnew").unwrap();
        assert_eq!(latest_frame(&udid).unwrap(), b"\x89PNG\r\n\x1a\nnew");
        drop(run);
        assert_eq!(latest_frame(&udid), None, "the run ended");

        // Not a PNG (a half-written file, say): no frame.
        std::fs::write(dir.join(FRAME), b"garbage").unwrap();
        assert_eq!(latest_frame(&udid), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_udid_is_only_ever_one_folder() {
        assert!(run_dir("A1B2-C3").ends_with("A1B2-C3"));
        assert!(run_dir("../../etc").ends_with("etc"));
        assert_eq!(folder_name("../x/y"), "xy");
    }

    #[test]
    fn each_run_has_its_own_control_token() {
        let udid = format!("TEST-{}-TOKEN", std::process::id());
        let first = RunDir::new(&udid, BOTH).unwrap();
        let token = control_token(&udid).unwrap();
        assert_eq!(token.len(), 48);
        // A newer run replaces it; the older one ending leaves it alone.
        let second = RunDir::new(&udid, BOTH).unwrap();
        let newer = control_token(&udid).unwrap();
        assert_ne!(token, newer);
        drop(first);
        assert_eq!(control_token(&udid), Some(newer));
        drop(second);
        assert_eq!(control_token(&udid), None);

        let frames_only = RunDir::new(
            &udid,
            Features {
                frames: true,
                control: false,
            },
        )
        .unwrap();
        assert_eq!(control_token(&udid), None);
        drop(frames_only);
        let _ = std::fs::remove_dir_all(run_dir(&udid));
    }

    #[test]
    fn the_app_gets_the_helper_the_folder_and_what_to_do() {
        let udid = format!("TEST-{}-ENV", std::process::id());
        let run = RunDir::new(&udid, BOTH).unwrap();
        let env = run.launch_env(Path::new("/h/righelper.dylib"), BOTH);
        let keys: Vec<&str> = env.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            keys,
            [
                "SIMCTL_CHILD_DYLD_INSERT_LIBRARIES",
                "SIMCTL_CHILD_RIG_DIR",
                "SIMCTL_CHILD_RIG_FRAMES",
                "SIMCTL_CHILD_RIG_CONTROL_TOKEN"
            ]
        );
        assert_eq!(env[0].1, OsString::from("/h/righelper.dylib"));
        assert_eq!(env[1].1, run.dir().as_os_str());
        assert_eq!(env[3].1, OsString::from(control_token(&udid).unwrap()));

        let control_only = Features {
            frames: false,
            control: true,
        };
        let env = run.launch_env(Path::new("/h/righelper.dylib"), control_only);
        assert!(env.iter().all(|(k, _)| *k != "SIMCTL_CHILD_RIG_FRAMES"));
        drop(run);
        let _ = std::fs::remove_dir_all(run_dir(&udid));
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
        for word in [
            "RIG_DIR",
            "RIG_FRAMES",
            "RIG_CONTROL_TOKEN",
            "renderInContext",
            "control.json",
            "accessibilityActivate",
        ] {
            assert!(SOURCE.contains(word), "{word}");
        }
    }
}
