//! iOS simulators: reading `simctl list devices -j`, choosing one, and
//! finding the app a build made for it. Builds on every OS; the calls to
//! `simctl` are in `simctl.rs`, on macOS only.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rig_proto::methods::{PLATFORM_IOS, Simulator};
use serde::Deserialize;

use crate::AppleError;

const RUNTIME_PREFIX: &str = "com.apple.CoreSimulator.SimRuntime.";

#[derive(Deserialize)]
struct Devices {
    devices: BTreeMap<String, Vec<Device>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    udid: String,
    name: String,
    state: String,
    #[serde(default = "yes")]
    is_available: bool,
}

fn yes() -> bool {
    true
}

/// `com.apple.CoreSimulator.SimRuntime.iOS-26-2` becomes `iOS 26.2`.
fn runtime_name(id: &str) -> Option<String> {
    let rest = id.strip_prefix(RUNTIME_PREFIX)?;
    let (os, version) = rest.split_once('-')?;
    Some(format!("{os} {}", version.replace('-', ".")))
}

/// The iOS simulators in `xcrun simctl list devices -j` output, newest
/// runtime first, in simctl's order within a runtime.
pub fn parse_devices(json: &str) -> Result<Vec<Simulator>, AppleError> {
    let parsed: Devices = serde_json::from_str(json).map_err(|e| AppleError::Parse {
        tool: "simctl list",
        message: e.to_string(),
    })?;
    let mut sims: Vec<Simulator> = parsed
        .devices
        .into_iter()
        .filter_map(|(runtime, devices)| Some((runtime_name(&runtime)?, devices)))
        .filter(|(runtime, _)| runtime.starts_with("iOS "))
        .flat_map(|(runtime, devices)| {
            devices
                .into_iter()
                .filter(|d| d.is_available)
                .map(move |d| Simulator {
                    udid: d.udid,
                    name: d.name,
                    runtime: runtime.clone(),
                    state: d.state,
                    platform: PLATFORM_IOS.to_owned(),
                    physical: false,
                    node: None,
                })
        })
        .collect();
    // Stable: keeps simctl's order inside each runtime.
    sims.sort_by_key(|s| Reverse(version(&s.runtime)));
    Ok(sims)
}

#[derive(Deserialize)]
struct Runtimes {
    runtimes: Vec<Runtime>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Runtime {
    identifier: String,
    #[serde(default)]
    platform: String,
    #[serde(default)]
    is_available: bool,
    #[serde(default)]
    version: String,
    #[serde(default)]
    supported_device_types: Vec<DeviceType>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceType {
    name: String,
    identifier: String,
    #[serde(default)]
    product_family: String,
}

/// A simulator to create when there is none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDevice {
    pub name: String,
    pub device_type: String,
    pub runtime: String,
}

/// The device Xcode would make on a fresh install, from `xcrun simctl list
/// runtimes -j`: an `iPhone 17` (else the first iPhone) on the newest
/// available iOS runtime.
pub fn default_device(json: &str) -> Result<Option<NewDevice>, AppleError> {
    let parsed: Runtimes = serde_json::from_str(json).map_err(|e| AppleError::Parse {
        tool: "simctl list runtimes",
        message: e.to_string(),
    })?;
    let newest = parsed
        .runtimes
        .into_iter()
        .filter(|r| r.is_available && r.platform == "iOS")
        .max_by_key(|r| version(&format!("iOS {}", r.version)));
    let Some(runtime) = newest else {
        return Ok(None);
    };
    let iphones = || {
        runtime
            .supported_device_types
            .iter()
            .filter(|t| t.product_family == "iPhone")
    };
    let chosen = iphones()
        .find(|t| t.name == "iPhone 17")
        .or_else(|| iphones().next());
    Ok(chosen.map(|t| NewDevice {
        name: t.name.clone(),
        device_type: t.identifier.clone(),
        runtime: runtime.identifier.clone(),
    }))
}

/// A simulator of the first of `types` (device type names, best first) that
/// an available iOS runtime supports, on the newest such runtime; named
/// like its type. From `xcrun simctl list runtimes -j`.
pub fn new_device_of(json: &str, types: &[&str]) -> Result<Option<NewDevice>, AppleError> {
    let parsed: Runtimes = serde_json::from_str(json).map_err(|e| AppleError::Parse {
        tool: "simctl list runtimes",
        message: e.to_string(),
    })?;
    let mut runtimes: Vec<&Runtime> = parsed
        .runtimes
        .iter()
        .filter(|r| r.is_available && r.platform == "iOS")
        .collect();
    runtimes.sort_by_key(|r| Reverse(version(&format!("iOS {}", r.version))));
    for wanted in types {
        for runtime in &runtimes {
            if let Some(t) = runtime
                .supported_device_types
                .iter()
                .find(|t| t.name.eq_ignore_ascii_case(wanted))
            {
                return Ok(Some(NewDevice {
                    name: t.name.clone(),
                    device_type: t.identifier.clone(),
                    runtime: runtime.identifier.clone(),
                }));
            }
        }
    }
    Ok(None)
}

/// `iOS 26.2` as numbers, for comparing.
fn version(runtime: &str) -> Vec<u32> {
    runtime
        .rsplit(' ')
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|n| n.parse().unwrap_or(0))
        .collect()
}

fn is_iphone(sim: &Simulator) -> bool {
    sim.name.starts_with("iPhone")
}

/// The simulator called `wanted` (a UDID or a name, any case); booted ones
/// and newer runtimes win when names repeat.
fn find<'a>(sims: &'a [Simulator], wanted: &str) -> Result<&'a Simulator, AppleError> {
    if let Some(sim) = sims.iter().find(|s| s.udid.eq_ignore_ascii_case(wanted)) {
        return Ok(sim);
    }
    let named = || sims.iter().filter(|s| s.name.eq_ignore_ascii_case(wanted));
    named()
        .find(|s| s.is_booted())
        .or_else(|| named().next())
        .ok_or_else(|| {
            let mut names: Vec<&str> = sims.iter().map(|s| s.name.as_str()).collect();
            names.dedup();
            AppleError::Choice(format!(
                "no simulator called {wanted:?}; there are: {}",
                names.join(", ")
            ))
        })
}

fn none_installed() -> AppleError {
    AppleError::Choice(
        "this Mac has no iOS simulators; install the iOS platform in Xcode › Settings › \
         Components"
            .to_owned(),
    )
}

/// The simulator to run on: the one asked for, else a booted iPhone, else
/// any booted one, else the first iPhone of the newest runtime.
pub fn choose_for_run(sims: &[Simulator], wanted: Option<&str>) -> Result<Simulator, AppleError> {
    if let Some(wanted) = wanted {
        return find(sims, wanted).cloned();
    }
    sims.iter()
        .find(|s| s.is_booted() && is_iphone(s))
        .or_else(|| sims.iter().find(|s| s.is_booted()))
        .or_else(|| sims.iter().find(|s| is_iphone(s)))
        .or_else(|| sims.first())
        .cloned()
        .ok_or_else(none_installed)
}

/// The simulator to look at: the one asked for, else a booted one.
pub fn choose_booted(sims: &[Simulator], wanted: Option<&str>) -> Result<Simulator, AppleError> {
    if let Some(wanted) = wanted {
        return find(sims, wanted).cloned();
    }
    if sims.is_empty() {
        return Err(none_installed());
    }
    sims.iter()
        .find(|s| s.is_booted() && is_iphone(s))
        .or_else(|| sims.iter().find(|s| s.is_booted()))
        .cloned()
        .ok_or_else(|| {
            AppleError::Choice(
                "no simulator is running; start the app with `rig run`, or name a simulator"
                    .to_owned(),
            )
        })
}

/// `xcodebuild -destination` for one simulator.
pub fn destination(udid: &str) -> String {
    format!("platform=iOS Simulator,id={udid}")
}

/// Where a simulator build of `configuration` puts its products, under the
/// node's derived data.
pub fn products_dir(derived_data: &Path, configuration: &str) -> PathBuf {
    derived_data
        .join("Build")
        .join("Products")
        .join(format!("{configuration}-iphonesimulator"))
}

/// The app a build made: `<scheme>.app` if there is one, else the newest
/// `.app` (test runners left out).
pub fn find_app(products: &Path, scheme: Option<&str>) -> Result<PathBuf, AppleError> {
    if let Some(scheme) = scheme {
        let app = products.join(format!("{scheme}.app"));
        if app.is_dir() {
            return Ok(app);
        }
    }
    let entries = std::fs::read_dir(products).map_err(|e| {
        AppleError::Choice(format!(
            "the build made no app in {}: {e}",
            products.display()
        ))
    })?;
    entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            name.ends_with(".app") && !name.ends_with("-Runner.app") && p.is_dir()
        })
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
        .ok_or_else(|| {
            AppleError::Choice(format!(
                "the build made no app in {}; is the scheme an iOS app?",
                products.display()
            ))
        })
}

/// `simctl launch` prints `<bundle id>: <pid>` on its stdout. That goes
/// through a pipe, so it arrives when the app stops, after everything else:
/// it is left out of the app's log.
pub fn is_launch_line(line: &str, bundle: &str) -> bool {
    line.strip_prefix(bundle)
        .and_then(|rest| rest.strip_prefix(": "))
        .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `launchctl list`, run inside a simulator, shows the app with
/// `bundle`: iOS runs it as `UIKitApplication:<bundle>[<id>][...]`.
pub fn lists_app(launchctl: &str, bundle: &str) -> bool {
    let label = format!("UIKitApplication:{bundle}[");
    launchctl.lines().any(|line| line.contains(&label))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_app_in_launchctl_list() {
        let list = "PID\tStatus\tLabel\n\
            21881\t0\tcom.apple.SpringBoard\n\
            22191\t0\tUIKitApplication:dev.rig.HelloRigDuo[b2f4][rb-legacy]\n";
        assert!(lists_app(list, "dev.rig.HelloRigDuo"));
        assert!(
            !lists_app(list, "dev.rig.HelloRig"),
            "a prefix is another app"
        );
        assert!(!lists_app("PID\tStatus\tLabel\n", "dev.rig.HelloRigDuo"));
    }

    fn sims() -> Vec<Simulator> {
        let text = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/simctl-devices.json"),
        )
        .unwrap();
        parse_devices(&text).unwrap()
    }

    #[test]
    fn parses_ios_devices_newest_first() {
        let sims = sims();
        let names: Vec<(&str, &str)> = sims
            .iter()
            .map(|s| (s.name.as_str(), s.runtime.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("iPhone 17 Pro", "iOS 26.2"),
                ("iPhone 17", "iOS 26.2"),
                ("iPad Pro 11-inch (M5)", "iOS 26.2"),
                ("iPhone 16", "iOS 18.6"),
            ],
            "watchOS and unavailable devices are left out"
        );
        assert_eq!(
            runtime_name("com.apple.CoreSimulator.SimRuntime.iOS-26-2").as_deref(),
            Some("iOS 26.2")
        );
        assert!(version("iOS 26.10") > version("iOS 26.2"));
    }

    #[test]
    fn default_device_is_an_iphone_17_on_the_newest_runtime() {
        let text = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/simctl-runtimes.json"),
        )
        .unwrap();
        assert_eq!(
            default_device(&text).unwrap(),
            Some(NewDevice {
                name: "iPhone 17".into(),
                device_type: "com.apple.CoreSimulator.SimDeviceType.iPhone-17".into(),
                runtime: "com.apple.CoreSimulator.SimRuntime.iOS-26-3".into(),
            })
        );
        assert_eq!(default_device(r#"{"runtimes": []}"#).unwrap(), None);
    }

    #[test]
    fn run_choice() {
        let mut sims = sims();
        assert_eq!(choose_for_run(&sims, None).unwrap().name, "iPhone 17 Pro");
        sims[1].state = "Booted".into();
        assert_eq!(choose_for_run(&sims, None).unwrap().name, "iPhone 17");
        assert_eq!(
            choose_for_run(&sims, Some("iphone 16")).unwrap().runtime,
            "iOS 18.6"
        );
        let udid = sims[2].udid.clone();
        assert_eq!(choose_for_run(&sims, Some(&udid)).unwrap().udid, udid);
        let missing = choose_for_run(&sims, Some("Pixel"))
            .unwrap_err()
            .to_string();
        assert!(missing.contains("iPhone 17 Pro, iPhone 17"), "{missing}");
        assert!(choose_for_run(&[], None).is_err());
    }

    #[test]
    fn booted_choice() {
        let mut sims = sims();
        let none = choose_booted(&sims, None).unwrap_err().to_string();
        assert!(none.contains("no simulator is running"), "{none}");
        sims[2].state = "Booted".into();
        assert_eq!(
            choose_booted(&sims, None).unwrap().name,
            "iPad Pro 11-inch (M5)"
        );
        sims[3].state = "Booted".into();
        assert_eq!(choose_booted(&sims, None).unwrap().name, "iPhone 16");
    }

    #[test]
    fn app_choice() {
        let tmp = tempfile::tempdir().unwrap();
        let products = products_dir(tmp.path(), "Debug");
        assert!(find_app(&products, None).is_err());
        std::fs::create_dir_all(products.join("HelloRigUITests-Runner.app")).unwrap();
        assert!(find_app(&products, None).is_err());
        std::fs::create_dir_all(products.join("Hello.app")).unwrap();
        assert_eq!(
            find_app(&products, Some("HelloRig")).unwrap(),
            products.join("Hello.app")
        );
        std::fs::create_dir_all(products.join("HelloRig.app")).unwrap();
        assert_eq!(
            find_app(&products, Some("HelloRig")).unwrap(),
            products.join("HelloRig.app")
        );
    }

    #[test]
    fn launch_line() {
        assert!(is_launch_line(
            "dev.rig.HelloRig: 28859",
            "dev.rig.HelloRig"
        ));
        assert!(!is_launch_line(
            "dev.rig.HelloRig: started",
            "dev.rig.HelloRig"
        ));
        assert!(!is_launch_line("dev.rig.HelloRig: ", "dev.rig.HelloRig"));
        assert!(!is_launch_line("HelloRig started", "dev.rig.HelloRig"));
    }
}
