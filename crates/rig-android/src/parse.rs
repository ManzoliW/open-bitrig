//! Pure parsers for the SDK tools' text output, so they can be tested
//! without an SDK.

use std::collections::HashMap;
use std::path::{Component, MAIN_SEPARATOR, Path, PathBuf};

use rig_proto::methods::{Diagnostic, Severity};

use crate::AppId;

/// One line of `adb devices -l`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AdbDevice {
    pub serial: String,
    /// adb's word: `device`, `offline`, `unauthorized`, `no permissions`...
    pub state: String,
    /// The `model:` field, with adb's underscores for spaces.
    pub model: Option<String>,
}

impl AdbDevice {
    pub fn is_emulator(&self) -> bool {
        self.serial.starts_with("emulator-")
    }

    pub fn online(&self) -> bool {
        self.state == "device"
    }
}

/// `adb devices -l`.
pub(crate) fn adb_devices(out: &str) -> Vec<AdbDevice> {
    let mut devices = Vec::new();
    for line in out.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("List of devices") || line.starts_with('*') {
            continue;
        }
        let Some((serial, state, rest)) = serial_and_state(line) else {
            continue;
        };
        let model = rest
            .split_whitespace()
            .find_map(|w| w.strip_prefix("model:"))
            .filter(|m| !m.is_empty())
            .map(str::to_owned);
        devices.push(AdbDevice {
            serial: serial.to_owned(),
            state: state.to_owned(),
            model,
        });
    }
    devices
}

/// adb's words for a device's state.
const STATES: [&str; 11] = [
    "device",
    "offline",
    "unauthorized",
    "authorizing",
    "connecting",
    "no permissions",
    "recovery",
    "sideload",
    "bootloader",
    "rescue",
    "host",
];

/// Splits a line at its state. A serial found over Wi-Fi can hold spaces
/// (`adb-R58M-x1Y2 (2)._adb-tls-connect._tcp`), so the state is the first
/// word adb uses for one; else the second word.
fn serial_and_state(line: &str) -> Option<(&str, &str, &str)> {
    for (at, _) in line.match_indices(char::is_whitespace) {
        let after = line[at..].trim_start();
        let state = STATES.into_iter().find(|state| {
            after
                .strip_prefix(state)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
        });
        if let Some(state) = state {
            return Some((line[..at].trim_end(), state, &after[state.len()..]));
        }
    }
    let (serial, rest) = line.split_once(char::is_whitespace)?;
    let rest = rest.trim_start();
    let (state, rest) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    Some((serial, state, rest))
}

/// rig's word for a state adb reports (an online device is `Booted` or
/// `Booting`, which the caller decides from `sys.boot_completed`).
pub(crate) fn state_label(adb_state: &str) -> String {
    match adb_state {
        "device" => "Booted".to_owned(),
        "offline" => "Offline".to_owned(),
        "unauthorized" => "Unauthorized".to_owned(),
        "authorizing" => "Authorizing".to_owned(),
        "no permissions" => "NoPermissions".to_owned(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(c) => c.to_uppercase().chain(chars).collect(),
                None => "Unknown".to_owned(),
            }
        }
    }
}

/// What to do about a device adb has just failed to reach, from its error
/// (`error: device unauthorized.`, `error: device 'R58M' not found`).
pub(crate) fn device_trouble(message: &str, serial: &str) -> Option<String> {
    let error = message.lines().map(str::trim).find_map(|l| {
        l.strip_prefix("error: ")
            .or_else(|| l.strip_prefix("adb: "))
    })?;
    // It goes on with the APK's path, which can hold any of these words.
    if error.starts_with("failed to install") {
        return None;
    }
    if error.contains("unauthorized") {
        crate::trouble(serial, "Unauthorized")
    } else if error.contains("still authorizing") || error.contains("still connecting") {
        crate::trouble(serial, "Connecting")
    } else if error.contains("offline") && serial.starts_with("emulator-") {
        Some(format!(
            "{serial} is offline: it may still be starting; try again in a while, or restart it"
        ))
    } else if error.contains("offline") {
        crate::trouble(serial, "Offline")
    } else if error.contains("no permissions") || error.contains("insufficient permissions") {
        crate::trouble(serial, "NoPermissions")
    } else if error.contains(&format!("device '{serial}' not found")) || error == "closed" {
        Some(format!(
            "{serial} is not connected any more: check its cable or Wi-Fi, and see `rig sim list`"
        ))
    } else {
        None
    }
}

/// `adb install`'s error, with what to do about those a phone gives.
pub(crate) fn install_failure(said: &str, package: &str) -> String {
    let what = if said.contains("INSTALL_FAILED_UPDATE_INCOMPATIBLE") {
        format!(
            "\nThe device has {package} signed with another key (from a store, or another \
             computer): uninstall it there first (its data goes too)"
        )
    } else if said.contains("INSTALL_FAILED_VERSION_DOWNGRADE") {
        format!("\nThe device has a newer version of {package}: uninstall it there first")
    } else if said.contains("INSTALL_FAILED_USER_RESTRICTED") {
        "\nThe device refused: accept its install prompt, or turn on \"Install via USB\" in its \
         Developer options"
            .to_owned()
    } else if said.contains("INSTALL_FAILED_INSUFFICIENT_STORAGE") {
        "\nThe device is out of space".to_owned()
    } else if said.contains("INSTALL_FAILED_OLDER_SDK") {
        "\nThe device's Android is older than the app's minSdk".to_owned()
    } else {
        String::new()
    };
    format!("install failed: {}{what}", said.trim())
}

/// `emulator -list-avds`: one name per line; newer emulators may add log
/// lines such as `INFO    | Storing crashdata in: ...`.
pub(crate) fn avd_list(out: &str) -> Vec<String> {
    out.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.contains(char::is_whitespace) && !l.contains('|'))
        .map(str::to_owned)
        .collect()
}

/// `adb emu avd name`: the name, then `OK`.
pub(crate) fn avd_name(out: &str) -> Option<String> {
    out.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .filter(|l| *l != "OK" && !l.starts_with("KO"))
        .map(str::to_owned)
}

/// `adb shell getprop`: `[key]: [value]` lines.
pub(crate) fn getprops(out: &str) -> HashMap<String, String> {
    let mut props = HashMap::new();
    for line in out.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('[') else {
            continue;
        };
        let Some((key, value)) = rest.split_once("]: [") else {
            continue;
        };
        let value = value.strip_suffix(']').unwrap_or(value);
        props.insert(key.to_owned(), value.to_owned());
    }
    props
}

/// `Android <release> (API <sdk>)` from the properties.
pub(crate) fn runtime(props: &HashMap<String, String>) -> String {
    let get = |k: &str| props.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
    match (get("ro.build.version.release"), get("ro.build.version.sdk")) {
        (Some(release), Some(sdk)) => format!("Android {release} (API {sdk})"),
        (Some(release), None) => format!("Android {release}"),
        (None, Some(sdk)) => format!("API {sdk}"),
        (None, None) => String::new(),
    }
}

pub(crate) fn boot_completed(props: &HashMap<String, String>) -> bool {
    props.get("sys.boot_completed").map(|v| v.trim()) == Some("1")
}

/// `aapt2 dump badging`.
pub(crate) fn badging(out: &str) -> Option<AppId> {
    let mut package = None;
    let mut activity = None;
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("package:") {
            package = package.or_else(|| quoted_attr(rest, "name"));
        } else if let Some(rest) = line.strip_prefix("launchable-activity:") {
            activity = activity.or_else(|| quoted_attr(rest, "name"));
        }
    }
    Some(AppId {
        package: package?,
        activity,
    })
}

/// `name='value'` in a badging line.
fn quoted_attr(line: &str, name: &str) -> Option<String> {
    let needle = format!("{name}='");
    let mut search = line;
    loop {
        let at = search.find(&needle)?;
        let before = search[..at].chars().last();
        let after = &search[at + needle.len()..];
        if before.is_none_or(char::is_whitespace) {
            let end = after.find('\'')?;
            let value = &after[..end];
            return (!value.is_empty()).then(|| value.to_owned());
        }
        search = after;
    }
}

/// Tags the Android framework logs under from inside every app's process,
/// about drawing, frames and process start-up rather than the app itself.
/// Their lines below `W` are left out of a run's log (see [`logcat_line`]).
const FRAMEWORK_TAGS: &[&str] = &[
    "BLASTBufferQueue",
    "Choreographer",
    "CompatChangeReporter",
    "DisplayManager",
    "EGL_emulation",
    "GFXSTREAM",
    "GraphicsEnvironment",
    "HWUI",
    "HostConnection",
    "ImeTracker",
    "InputMethodManager",
    "InsetsController",
    "OpenGLRenderer",
    "Surface",
    "SurfaceSyncGroup",
    "ViewRootImpl",
    "WindowOnBackDispatcher",
    "Zygote",
    "libEGL",
    "libprocessgroup",
    "nativeloader",
    "ziparchive",
];

/// Whether a line is the framework's chatter from inside the app's process:
/// below `W`, and tagged with a [`FRAMEWORK_TAGS`] tag, a view root
/// (`VRI[MainActivity]`), or the runtime's tag, which is the process name
/// cut to its last 15 characters (`ev.rig.hellorig` for
/// `dev.rig.hellorig`). Warnings, errors and crashes always show.
fn framework_noise(priority: u8, tag: &str, package: &str) -> bool {
    if !matches!(priority, b'V' | b'D' | b'I') {
        return false;
    }
    FRAMEWORK_TAGS.contains(&tag) || tag.starts_with("VRI[") || tag == runtime_tag(package)
}

/// The tag Android's runtime logs under for a process: its name, cut to
/// the last 15 characters (`dev.rig.hellorig` gives `ev.rig.hellorig`).
fn runtime_tag(package: &str) -> &str {
    // Package names are ASCII, so this is a character boundary.
    package
        .char_indices()
        .rev()
        .nth(14)
        .map_or(package, |(i, _)| &package[i..])
}

/// One `logcat -v brief` line (`I/Tag(  123): message`) as the text rig
/// shows: the message, prefixed with the tag unless it is the app's own
/// stdout/stderr. `None` for logcat's own `--------- beginning of` lines,
/// and, when `quiet` names the app's package, for the framework's chatter
/// from inside its process ([`framework_noise`]).
pub(crate) fn logcat_line(line: &str, quiet: Option<&str>) -> Option<String> {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.starts_with("--------- ") {
        return None;
    }
    let Some((tag, message)) = brief(line) else {
        return Some(line.to_owned());
    };
    if let Some(package) = quiet
        && framework_noise(line.as_bytes()[0], tag, package)
    {
        return None;
    }
    if tag == "System.out" || tag == "System.err" {
        Some(message.to_owned())
    } else {
        Some(format!("{tag}: {message}"))
    }
}

fn brief(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    if bytes.len() < 3 || bytes[1] != b'/' || !b"VDIWEFS".contains(&bytes[0]) {
        return None;
    }
    let close = line
        .find("): ")
        .or_else(|| line.ends_with("):").then(|| line.len() - 2))?;
    let open = line[..close].rfind('(')?;
    if open < 2
        || !line[open + 1..close]
            .trim()
            .chars()
            .all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let tag = line[2..open].trim_end();
    let message = line.get(close + 3..).unwrap_or("");
    Some((tag, message))
}

/// A diagnostic before its path is made relative.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Raw {
    severity: Severity,
    path: String,
    line: Option<u32>,
    column: Option<u32>,
    message: String,
    category: &'static str,
}

/// Compiler errors and warnings in Gradle's output: Kotlin (`e: file:///...`
/// and the older `e: C:\x.kt: (8, 13): ...`), javac (`X.java:8: error: ...`)
/// and AAPT (`ERROR: x.xml:12: AAPT: error: ...`). Paths inside `dir` are
/// made relative to it.
pub(crate) fn diagnostics(lines: &[String], dir: &Path) -> Vec<Diagnostic> {
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_owned());
    let mut out: Vec<Diagnostic> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let line = line.trim_end_matches(['\r', '\n']);
        let raw = kotlin(line).or_else(|| aapt(line)).or_else(|| {
            javac(line).map(|mut raw| {
                raw.column = caret_column(lines, i);
                raw
            })
        });
        let Some(raw) = raw else { continue };
        let (file, path) = locate(&raw.path, &dir);
        let diagnostic = Diagnostic {
            severity: raw.severity,
            message: raw.message,
            file: Some(file),
            path,
            line: raw.line,
            column: raw.column,
            category: Some(raw.category.to_owned()),
        };
        if !out.contains(&diagnostic) {
            out.push(diagnostic);
        }
    }
    out
}

/// What Gradle says went wrong (`* What went wrong:` and the lines after
/// it), for a failed build without compiler errors.
pub(crate) fn what_went_wrong(lines: &[String]) -> Option<String> {
    let start = lines
        .iter()
        .position(|l| l.trim() == "* What went wrong:")?;
    let text: Vec<&str> = lines[start + 1..]
        .iter()
        .map(|l| l.trim())
        .take_while(|l| !l.is_empty() && !l.starts_with("* "))
        .collect();
    (!text.is_empty()).then(|| text.join(" "))
}

fn kotlin(line: &str) -> Option<Raw> {
    let line = line.trim_start();
    let (severity, rest) = match line.strip_prefix("e: ") {
        Some(rest) => (Severity::Error, rest),
        None => (Severity::Warning, line.strip_prefix("w: ")?),
    };
    if let Some(url) = rest.strip_prefix("file://") {
        let (at, line_no, column, message) = url_location(url)?;
        let mut path = percent_decode(&url[..at]);
        // `/C:/x` is `C:/x`.
        let b = path.as_bytes();
        if b.len() > 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
            path.remove(0);
        }
        return Some(Raw {
            severity,
            path,
            line: Some(line_no),
            column,
            message: message.trim().to_owned(),
            category: "Kotlin compiler",
        });
    }
    // Older form: `C:\x\Main.kt: (8, 13): message`.
    let at = rest.find(": (")?;
    let path = &rest[..at];
    let after = &rest[at + 3..];
    let close = after.find(')')?;
    let (l, c) = after[..close].split_once(',')?;
    let message = after[close + 1..].strip_prefix(':').unwrap_or("");
    Some(Raw {
        severity,
        path: path.to_owned(),
        line: Some(l.trim().parse().ok()?),
        column: Some(c.trim().parse().ok()?),
        message: message.trim().to_owned(),
        category: "Kotlin compiler",
    })
}

/// In `/x/Main.kt:8:13 message`: where the path ends, the line, the
/// column and the message.
fn url_location(url: &str) -> Option<(usize, u32, Option<u32>, &str)> {
    for (at, _) in url.match_indices(':') {
        let after = &url[at + 1..];
        let digits = after.chars().take_while(char::is_ascii_digit).count();
        if at == 0 || digits == 0 {
            continue;
        }
        let line: u32 = after[..digits].parse().ok()?;
        let mut rest = &after[digits..];
        let mut column = None;
        if let Some(r) = rest.strip_prefix(':') {
            let d = r.chars().take_while(char::is_ascii_digit).count();
            if d > 0 {
                column = r[..d].parse().ok();
                rest = &r[d..];
            }
        }
        if rest.is_empty() || rest.starts_with(' ') {
            return Some((at, line, column, rest));
        }
    }
    None
}

fn javac(line: &str) -> Option<Raw> {
    for (marker, severity) in [
        (": error: ", Severity::Error),
        (": warning: ", Severity::Warning),
    ] {
        let Some(at) = line.find(marker) else {
            continue;
        };
        let head = &line[..at];
        let colon = head.rfind(':')?;
        let line_no: u32 = head[colon + 1..].parse().ok()?;
        let path = head[..colon].trim();
        if !path.ends_with(".java") {
            return None;
        }
        return Some(Raw {
            severity,
            path: path.to_owned(),
            line: Some(line_no),
            column: None,
            message: line[at + marker.len()..].trim().to_owned(),
            category: "Java compiler",
        });
    }
    None
}

/// javac prints the source line, then a line with `^` under the column.
fn caret_column(lines: &[String], i: usize) -> Option<u32> {
    let caret = lines.get(i + 2)?.trim_end();
    let col = caret.find('^')?;
    if caret.trim() != "^" {
        return None;
    }
    u32::try_from(col + 1).ok()
}

fn aapt(line: &str) -> Option<Raw> {
    let rest = line.trim_start().strip_prefix("ERROR:")?.trim_start();
    let at = rest.find(": AAPT: error: ")?;
    let message = &rest[at + ": AAPT: error: ".len()..];
    let head = &rest[..at];
    let (path, line_no) = match head.rfind(':') {
        Some(c) if head[c + 1..].chars().all(|ch| ch.is_ascii_digit()) && c + 1 < head.len() => {
            (&head[..c], head[c + 1..].parse().ok())
        }
        _ => (head, None),
    };
    Some(Raw {
        severity: Severity::Error,
        path: path.to_owned(),
        line: line_no,
        column: None,
        message: message.trim().to_owned(),
        category: "AAPT",
    })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = s.get(i + 1..i + 3)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `file` (relative to `dir` with the OS separator when inside it, else
/// the absolute path) and `path` (absolute, only when inside `dir`).
fn locate(raw: &str, dir: &Path) -> (String, Option<String>) {
    let p = Path::new(raw);
    let normalized: PathBuf = p.components().collect();
    let mut file_parts = p.components();
    let mut inside = p.is_absolute();
    if inside {
        for want in dir.components() {
            if want == Component::CurDir {
                continue;
            }
            match file_parts.next() {
                Some(got) if same(got, want) => {}
                _ => {
                    inside = false;
                    break;
                }
            }
        }
    }
    if inside {
        let rest: Vec<String> = file_parts
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        if !rest.is_empty() {
            let sep = MAIN_SEPARATOR.to_string();
            return (
                rest.join(&sep),
                Some(normalized.to_string_lossy().into_owned()),
            );
        }
    }
    (normalized.to_string_lossy().into_owned(), None)
}

fn same(a: Component, b: Component) -> bool {
    if cfg!(windows) {
        a.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
    } else {
        a == b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adb_devices_l() {
        let out = "* daemon not running; starting now at tcp:5037\n\
* daemon started successfully\n\
List of devices attached\n\
emulator-5554          device product:sdk_gphone64_x86_64 model:sdk_gphone64_x86_64 device:emu64xa transport_id:1\n\
R58M123ABC             unauthorized usb:1-1 transport_id:3\n\
emulator-5556          offline transport_id:2\n\
0123456789ABCDEF       no permissions (user in plugdev group); see [http://developer.android.com/tools/device.html] usb:1-2\n\
1A2B3C                 device usb:1-3 product:panther model:Pixel_7 device:panther transport_id:4\n\
\n";
        let d = adb_devices(out);
        assert_eq!(d.len(), 5);
        assert_eq!(d[0].serial, "emulator-5554");
        assert!(d[0].online() && d[0].is_emulator());
        assert_eq!(d[0].model.as_deref(), Some("sdk_gphone64_x86_64"));
        assert_eq!(d[1].state, "unauthorized");
        assert_eq!(d[1].model, None);
        assert_eq!(d[2].state, "offline");
        assert!(d[2].is_emulator());
        assert_eq!(d[3].state, "no permissions");
        assert_eq!(d[4].model.as_deref(), Some("Pixel_7"));
        assert!(!d[4].is_emulator());
        assert_eq!(state_label("unauthorized"), "Unauthorized");
        assert_eq!(state_label("offline"), "Offline");
        assert_eq!(state_label("recovery"), "Recovery");
        assert!(adb_devices("List of devices attached\r\n\r\n").is_empty());
    }

    #[test]
    fn adb_devices_over_wifi() {
        let out = "adb-R58M123ABC-x1Y2z3 (2)._adb-tls-connect._tcp device product:o1s model:SM_G991B device:o1s transport_id:7\n\
192.168.1.20:5555      offline transport_id:8\n\
X1                     strange transport_id:9\n\
X2\tdevice\n";
        let d = adb_devices(out);
        let seen: Vec<_> = d.iter().map(|d| (&*d.serial, &*d.state)).collect();
        assert_eq!(
            seen,
            [
                ("adb-R58M123ABC-x1Y2z3 (2)._adb-tls-connect._tcp", "device"),
                ("192.168.1.20:5555", "offline"),
                ("X1", "strange"),
                ("X2", "device"),
            ]
        );
        assert_eq!(d[0].model.as_deref(), Some("SM_G991B"));
    }

    #[test]
    fn troubles_say_what_to_do() {
        for (message, says) in [
            (
                "error: device unauthorized.\nThis adb server's $ADB_VENDOR_KEYS is not set",
                "R58M has not allowed this computer",
            ),
            ("error: device offline", "R58M is offline"),
            ("adb: device 'R58M' not found", "not connected any more"),
            ("error: device 'R58M' not found", "not connected any more"),
            ("error: closed", "not connected any more"),
            (
                "error: insufficient permissions for device: user in plugdev group",
                "udev rules",
            ),
        ] {
            let trouble = device_trouble(message, "R58M").unwrap();
            assert!(trouble.contains(says), "{trouble}");
        }
        let emulator = device_trouble("error: device offline", "emulator-5554").unwrap();
        assert!(emulator.contains("still be starting"), "{emulator}");
        assert_eq!(device_trouble("exited with exit status: 1", "R58M"), None);
        assert_eq!(device_trouble("Killed", "R58M"), None);
        // The APK's path is no news about the device.
        let install = "adb: failed to install /src/offline-notes/app.apk: Failure [X]";
        assert_eq!(device_trouble(install, "R58M"), None);

        let failed = "adb: failed to install app.apk: Failure [INSTALL_FAILED_UPDATE_INCOMPATIBLE: \
                      signatures do not match]";
        let says = install_failure(failed, "a.b");
        assert!(says.contains("signatures do not match"), "{says}");
        assert!(says.contains("uninstall it there first"), "{says}");
        assert_eq!(
            install_failure("Failure [X]\n", "a.b"),
            "install failed: Failure [X]"
        );
    }

    #[test]
    fn avds_and_names() {
        let out = "INFO    | Storing crashdata in: C:\\x, detection is enabled for process: 1\r\nMedium_Phone_API_37.0\r\nPixel_Tablet\r\n";
        assert_eq!(avd_list(out), ["Medium_Phone_API_37.0", "Pixel_Tablet"]);
        assert_eq!(
            avd_name("Medium_Phone_API_37.0\r\nOK\r\n").as_deref(),
            Some("Medium_Phone_API_37.0")
        );
        assert_eq!(avd_name("OK\r\n"), None);
        assert_eq!(avd_name(""), None);
    }

    #[test]
    fn props() {
        let out = "[dalvik.vm.heapsize]: [512m]\r\n[ro.build.version.release]: [17]\n[ro.build.version.sdk]: [37]\n[sys.boot_completed]: [1]\n[weird]: [a]: [b]]\n";
        let p = getprops(out);
        assert_eq!(runtime(&p), "Android 17 (API 37)");
        assert!(boot_completed(&p));
        assert_eq!(p["weird"], "a]: [b]");
        let booting = getprops("[ro.build.version.sdk]: [37]\n[sys.boot_completed]: []\n");
        assert!(!boot_completed(&booting));
        assert_eq!(runtime(&booting), "API 37");
        assert_eq!(runtime(&HashMap::new()), "");
    }

    #[test]
    fn badging_output() {
        let out = "package: name='dev.rig.hellorig' versionCode='1' versionName='1.0' platformBuildVersionName='17' platformBuildVersionCode='37' compileSdkVersion='37'\n\
sdkVersion:'24'\n\
targetSdkVersion:'37'\n\
application-label:'HelloRig'\n\
application: label='HelloRig' icon='res/mipmap-anydpi/ic_launcher.xml'\n\
launchable-activity: name='dev.rig.hellorig.MainActivity'  label='' icon=''\n";
        assert_eq!(
            badging(out),
            Some(AppId {
                package: "dev.rig.hellorig".into(),
                activity: Some("dev.rig.hellorig.MainActivity".into()),
            })
        );
        let no_activity = "package: name='a.b' versionCode='1'\napplication: label='x'\n";
        assert_eq!(
            badging(no_activity),
            Some(AppId {
                package: "a.b".into(),
                activity: None
            })
        );
        assert_eq!(badging("ERROR: dump failed"), None);
    }

    #[test]
    fn logcat_brief() {
        assert_eq!(
            logcat_line("I/System.out( 4242): HelloRig started\r\n", None).as_deref(),
            Some("HelloRig started")
        );
        assert_eq!(
            logcat_line("D/HelloRig( 4242): tapped (x, y): 3", None).as_deref(),
            Some("HelloRig: tapped (x, y): 3")
        );
        assert_eq!(
            logcat_line("E/AndroidRuntime(12345): FATAL EXCEPTION: main", None).as_deref(),
            Some("AndroidRuntime: FATAL EXCEPTION: main")
        );
        assert_eq!(logcat_line("--------- beginning of main", None), None);
        assert_eq!(
            logcat_line("plain text", None).as_deref(),
            Some("plain text")
        );
    }

    #[test]
    fn logcat_quiet_drops_framework_chatter_only() {
        let q = Some("dev.rig.hellorig");
        let kept = [
            ("I/System.out(14906): HelloRig started", "HelloRig started"),
            (
                "I/HelloRig(14906): HelloRig started",
                "HelloRig: HelloRig started",
            ),
            (
                "E/AndroidRuntime(14906): FATAL EXCEPTION: main",
                "AndroidRuntime: FATAL EXCEPTION: main",
            ),
            (
                "W/HWUI    (14906): Failed to initialize 101010-2 format",
                "HWUI: Failed to initialize 101010-2 format",
            ),
            (
                "I/Choreographer2(14906): an app tag that only looks alike",
                "Choreographer2: an app tag that only looks alike",
            ),
            // The app's own tag, though the package name ends with it.
            (
                "I/hellorig(14906): tapped 1 times",
                "hellorig: tapped 1 times",
            ),
        ];
        for (line, shown) in kept {
            assert_eq!(logcat_line(line, q).as_deref(), Some(shown), "{line}");
        }
        let dropped = [
            "I/HWUI    (14906): Davey! duration=1761ms; Flags=1",
            "I/Choreographer(14906): Skipped 101 frames!  The application may be doing too much work",
            "I/libprocessgroup(14906): Created cgroup /sys/fs/cgroup/apps/uid_10235/pid_14906",
            "I/Zygote  (14906): Process 14906 created for dev.rig.hellorig",
            "I/ev.rig.hellorig(14906): Late-enabling -Xcheck:jni",
            "D/VRI[MainActivity](14906): WindowInsets changed",
            "D/CompatChangeReporter(14906): Compat change id reported: 376561342",
        ];
        for line in dropped {
            assert_eq!(logcat_line(line, q), None, "{line}");
            assert!(logcat_line(line, None).is_some(), "{line} without quiet");
        }
    }

    #[test]
    fn runtime_tag_is_the_last_15_characters() {
        assert_eq!(runtime_tag("dev.rig.hellorig"), "ev.rig.hellorig");
        assert_eq!(runtime_tag("com.example"), "com.example");
        assert_eq!(runtime_tag("abcdefghijklmno"), "abcdefghijklmno");
    }

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(str::to_owned).collect()
    }

    #[cfg(windows)]
    #[test]
    fn kotlin_and_javac_on_windows() {
        let dir = Path::new(r"C:\Users\dev\HelloRig");
        let log = lines(
            "> Task :app:compileDebugKotlin FAILED\n\
e: file:///C:/Users/dev/HelloRig/app/src/main/java/dev/rig/hellorig/MainActivity.kt:8:13 Unresolved reference 'Txt'.\n\
w: file:///C:/Users/dev/HelloRig/app/src/main/java/dev/rig/hellorig/Old%20File.kt:3:1 'foo' is deprecated.\n\
e: C:\\Users\\dev\\HelloRig\\app\\src\\main\\java\\Main.kt: (12, 5): Expecting ')'\n\
e: file:///D:/elsewhere/Lib.kt:1:2 Outside\n\
C:\\Users\\dev\\HelloRig\\app\\src\\main\\java\\dev\\Foo.java:8: error: cannot find symbol\n\
\x20       Strin x = null;\n\
\x20       ^\n\
  symbol:   class Strin\n\
ERROR: C:\\Users\\dev\\HelloRig\\app\\src\\main\\res\\layout\\main.xml:12: AAPT: error: resource string/nope not found.\n\
BUILD FAILED in 3s\n",
        );
        let d = diagnostics(&log, dir);
        assert_eq!(d.len(), 6, "{d:#?}");
        assert_eq!(d[0].severity, Severity::Error);
        assert_eq!(
            d[0].file.as_deref(),
            Some(r"app\src\main\java\dev\rig\hellorig\MainActivity.kt")
        );
        assert_eq!(
            d[0].path.as_deref(),
            Some(r"C:\Users\dev\HelloRig\app\src\main\java\dev\rig\hellorig\MainActivity.kt")
        );
        assert_eq!((d[0].line, d[0].column), (Some(8), Some(13)));
        assert_eq!(d[0].message, "Unresolved reference 'Txt'.");
        assert_eq!(d[0].category.as_deref(), Some("Kotlin compiler"));
        assert_eq!(d[1].severity, Severity::Warning);
        assert_eq!(
            d[1].file.as_deref(),
            Some(r"app\src\main\java\dev\rig\hellorig\Old File.kt")
        );
        assert_eq!(d[2].file.as_deref(), Some(r"app\src\main\java\Main.kt"));
        assert_eq!((d[2].line, d[2].column), (Some(12), Some(5)));
        assert_eq!(d[2].message, "Expecting ')'");
        assert_eq!(d[3].file.as_deref(), Some(r"D:\elsewhere\Lib.kt"));
        assert_eq!(d[3].path, None);
        assert_eq!(
            d[4].file.as_deref(),
            Some(r"app\src\main\java\dev\Foo.java")
        );
        assert_eq!((d[4].line, d[4].column), (Some(8), Some(9)));
        assert_eq!(d[4].message, "cannot find symbol");
        assert_eq!(d[4].category.as_deref(), Some("Java compiler"));
        assert_eq!(
            d[5].file.as_deref(),
            Some(r"app\src\main\res\layout\main.xml")
        );
        assert_eq!(d[5].line, Some(12));
        // The drive letter's case does not matter.
        let lower = diagnostics(&lines("e: file:///c:/Users/dev/HelloRig/A.kt:1:1 x"), dir);
        assert_eq!(lower[0].file.as_deref(), Some("A.kt"));
    }

    #[cfg(unix)]
    #[test]
    fn kotlin_and_javac_on_unix() {
        let dir = Path::new("/home/dev/HelloRig");
        let log = lines(
            "e: file:///home/dev/HelloRig/app/src/main/java/dev/rig/hellorig/MainActivity.kt:8:13 Unresolved reference 'Txt'.\n\
w: /home/dev/HelloRig/app/Old.kt: (3, 1): 'foo' is deprecated.\n\
/home/dev/HelloRig/app/src/Foo.java:8: warning: [deprecation] bar() has been deprecated\n\
e: file:///opt/lib/Lib.kt:1:2 Outside\n",
        );
        let d = diagnostics(&log, dir);
        assert_eq!(d.len(), 4, "{d:#?}");
        assert_eq!(
            d[0].file.as_deref(),
            Some("app/src/main/java/dev/rig/hellorig/MainActivity.kt")
        );
        assert_eq!(
            d[0].path.as_deref(),
            Some("/home/dev/HelloRig/app/src/main/java/dev/rig/hellorig/MainActivity.kt")
        );
        assert_eq!((d[0].line, d[0].column), (Some(8), Some(13)));
        assert_eq!(d[1].severity, Severity::Warning);
        assert_eq!(d[1].file.as_deref(), Some("app/Old.kt"));
        assert_eq!(d[2].severity, Severity::Warning);
        assert_eq!(d[2].file.as_deref(), Some("app/src/Foo.java"));
        assert_eq!(d[2].column, None);
        assert_eq!(d[3].file.as_deref(), Some("/opt/lib/Lib.kt"));
        assert_eq!(d[3].path, None);
    }

    #[test]
    fn non_diagnostics_are_ignored() {
        let log = lines(
            "> Task :app:compileDebugKotlin\n\
e: Daemon compilation failed: null\n\
warning: [options] source value 8 is obsolete\n\
Note: Some input files use unchecked or unsafe operations.\n\
BUILD SUCCESSFUL in 1s\n",
        );
        assert!(diagnostics(&log, Path::new("x")).is_empty());
    }

    #[test]
    fn gradle_failure_text() {
        let log = lines(
            "FAILURE: Build failed with an exception.\n\
\n\
* What went wrong:\n\
Task 'assembleDebug' not found in root project 'x'.\n\
\n\
* Try:\n",
        );
        assert_eq!(
            what_went_wrong(&log).as_deref(),
            Some("Task 'assembleDebug' not found in root project 'x'.")
        );
        assert_eq!(what_went_wrong(&lines("BUILD FAILED")), None);
    }
}
