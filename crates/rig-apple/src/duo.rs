//! Picking the simulators that stand in for an emulated iPhone Duo: a small
//! iPhone for the cover display, an iPad mini for the inner one. Pure, so it
//! is tested on every OS; `Xcode::duo_stand_ins` does the calls.
//!
//! For each display, in order:
//! 1. an existing simulator of one of the preset's stand-in types, best type
//!    first, a booted one before one that is shut down, newer runtimes
//!    first; for the inner display, one on the cover's runtime goes before
//!    all of these;
//! 2. one rig made earlier (`rig Duo cover`, `rig Duo inner`);
//! 3. a new one of the best stand-in type the newest iOS runtime supports,
//!    named like that (created by the caller);
//! 4. the smallest existing iPhone (or iPad), by name.

use rig_proto::methods::Simulator;
use rig_proto::presets::DisplaySpec;

use crate::AppleError;
use crate::sim::{NewDevice, new_device_of};

/// What to use for one display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StandIn {
    Existing(Simulator),
    /// Make this simulator, then use it.
    Create(NewDevice),
}

/// The name rig gives a simulator it creates for `display` (`cover`).
pub fn created_name(display: &str) -> String {
    format!("rig Duo {display}")
}

/// An existing simulator for `display`, without the last-resort fallback.
/// With `runtime` (the other display's, `iOS 17.5`), one on that runtime
/// goes first: both halves of one device should run the same iOS, and a
/// runtime the cover already runs on is one this Mac is known to manage.
pub fn existing(
    sims: &[Simulator],
    display: &DisplaySpec,
    runtime: Option<&str>,
) -> Option<Simulator> {
    let ours = created_name(&display.id);
    let wanted = || display.stand_ins.iter().chain(std::iter::once(&ours));
    let on_runtime = runtime.and_then(|runtime| {
        let same: Vec<Simulator> = sims
            .iter()
            .filter(|s| s.runtime == runtime)
            .cloned()
            .collect();
        wanted().find_map(|name| named(&same, name))
    });
    on_runtime.or_else(|| wanted().find_map(|name| named(sims, name)))
}

/// The simulator called `name`, a booted one first.
fn named(sims: &[Simulator], name: &str) -> Option<Simulator> {
    let all = || sims.iter().filter(|s| s.name.eq_ignore_ascii_case(name));
    all()
        .find(|s| s.is_booted())
        .or_else(|| all().next())
        .cloned()
}

/// How big a device is, by its name: smaller first. Only for the fallback,
/// when no stand-in type is there.
fn size_rank(name: &str) -> u8 {
    let has = |word: &str| name.contains(word);
    if has("mini") || has("SE") || name.ends_with('e') {
        0
    } else if has("Max") || has("Plus") || has("13-inch") || has("12.9-inch") {
        3
    } else if has("Pro") || has("Air") {
        2
    } else {
        1
    }
}

/// The smallest existing simulator of the display's family (`iPhone`).
pub fn smallest(sims: &[Simulator], display: &DisplaySpec) -> Option<Simulator> {
    let family = |s: &&Simulator| s.name.starts_with(&display.stand_in_family);
    // `min_by_key` keeps the first of equals: the list is newest runtime
    // first, and a booted one goes before.
    sims.iter()
        .filter(family)
        .min_by_key(|s| (size_rank(&s.name), !s.is_booted()))
        .cloned()
}

/// The stand-in for `display`, given the node's simulators and, when it has
/// them, `simctl list runtimes -j` (needed only to create one). `runtime`:
/// the other display's, preferred (see [`existing`]).
pub fn choose(
    sims: &[Simulator],
    runtimes_json: Option<&str>,
    display: &DisplaySpec,
    runtime: Option<&str>,
) -> Result<StandIn, AppleError> {
    if let Some(sim) = existing(sims, display, runtime) {
        return Ok(StandIn::Existing(sim));
    }
    if let Some(json) = runtimes_json {
        let types: Vec<&str> = display.stand_ins.iter().map(String::as_str).collect();
        if let Some(mut new) = new_device_of(json, &types)? {
            new.name = created_name(&display.id);
            return Ok(StandIn::Create(new));
        }
    }
    smallest(sims, display)
        .map(StandIn::Existing)
        .ok_or_else(|| {
            AppleError::Choice(format!(
                "no {} simulator for the iPhone Duo's {} ({}); install the iOS platform in Xcode › \
             Settings › Components, or create a {} in Xcode › Window › Devices and Simulators",
                display.stand_in_family,
                display.name.to_lowercase(),
                display.id,
                display
                    .stand_ins
                    .first()
                    .map_or("simulator", String::as_str),
            ))
        })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rig_proto::presets::{DISPLAY_COVER, DISPLAY_INNER, iphone_duo};

    use super::*;
    use crate::sim::parse_devices;

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures")
                .join(name),
        )
        .unwrap()
    }

    fn displays() -> (DisplaySpec, DisplaySpec) {
        let duo = iphone_duo();
        (
            duo.display(DISPLAY_COVER).unwrap().clone(),
            duo.display(DISPLAY_INNER).unwrap().clone(),
        )
    }

    fn existing_name(choice: StandIn) -> String {
        match choice {
            StandIn::Existing(sim) => format!("{} ({})", sim.name, sim.runtime),
            StandIn::Create(new) => panic!("wanted an existing one, got {new:?}"),
        }
    }

    #[test]
    fn picks_the_best_stand_ins_that_exist() {
        let sims = parse_devices(&fixture("simctl-devices-duo.json")).unwrap();
        let (cover, inner) = displays();
        assert_eq!(
            existing_name(choose(&sims, None, &cover, None).unwrap()),
            "iPhone SE (3rd generation) (iOS 26.2)"
        );
        assert_eq!(
            existing_name(choose(&sims, None, &inner, None).unwrap()),
            "iPad mini (A17 Pro) (iOS 26.2)"
        );
    }

    #[test]
    fn the_inner_display_runs_the_covers_ios_when_it_can() {
        let sims = parse_devices(&fixture("simctl-devices-duo.json")).unwrap();
        let (_, inner) = displays();
        // The cover is on iOS 18.6: a worse type on that runtime beats the
        // best type on another.
        assert_eq!(
            existing_name(choose(&sims, None, &inner, Some("iOS 18.6")).unwrap()),
            "iPad mini (6th generation) (iOS 18.6)"
        );
        // Nothing on the cover's runtime: the usual order.
        assert_eq!(
            existing_name(choose(&sims, None, &inner, Some("iOS 9.9")).unwrap()),
            "iPad mini (A17 Pro) (iOS 26.2)"
        );
    }

    #[test]
    fn a_booted_one_wins_among_the_same_type() {
        let mut sims = parse_devices(&fixture("simctl-devices-duo.json")).unwrap();
        let (cover, _) = displays();
        // The older runtime's SE is the booted one.
        let old = sims
            .iter_mut()
            .find(|s| s.name == "iPhone SE (3rd generation)" && s.runtime == "iOS 18.6")
            .unwrap();
        old.state = "Booted".into();
        assert_eq!(
            existing_name(choose(&sims, None, &cover, None).unwrap()),
            "iPhone SE (3rd generation) (iOS 18.6)"
        );
    }

    #[test]
    fn falls_back_down_the_list() {
        let sims = parse_devices(&fixture("simctl-devices-duo.json")).unwrap();
        let (cover, inner) = displays();
        let without = |gone: &str| -> Vec<Simulator> {
            sims.iter().filter(|s| s.name != gone).cloned().collect()
        };
        assert_eq!(
            existing_name(
                choose(&without("iPhone SE (3rd generation)"), None, &cover, None).unwrap()
            ),
            "iPhone 16e (iOS 26.2)"
        );
        assert_eq!(
            existing_name(choose(&without("iPad mini (A17 Pro)"), None, &inner, None).unwrap()),
            "iPad mini (6th generation) (iOS 18.6)"
        );
        let no_minis: Vec<Simulator> = sims
            .iter()
            .filter(|s| !s.name.starts_with("iPad mini"))
            .cloned()
            .collect();
        assert_eq!(
            existing_name(choose(&no_minis, None, &inner, None).unwrap()),
            "iPad (A16) (iOS 26.2)"
        );
    }

    #[test]
    fn reuses_the_one_rig_made() {
        let (cover, _) = displays();
        let sims = parse_devices(&fixture("simctl-devices.json")).unwrap();
        let mut ours = sims[1].clone();
        ours.name = "rig Duo cover".into();
        ours.udid = "OURS".into();
        let mut with_ours = sims.clone();
        with_ours.push(ours);
        let runtimes = fixture("simctl-runtimes.json");
        match choose(&with_ours, Some(&runtimes), &cover, None).unwrap() {
            StandIn::Existing(sim) => assert_eq!(sim.udid, "OURS"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn creates_one_when_none_exists() {
        // No stand-in type here: iPhone 17s, an iPad Pro and an iPhone 16.
        let sims = parse_devices(&fixture("simctl-devices.json")).unwrap();
        let runtimes = fixture("simctl-runtimes.json");
        let (cover, inner) = displays();
        assert_eq!(
            choose(&sims, Some(&runtimes), &cover, None).unwrap(),
            StandIn::Create(NewDevice {
                name: "rig Duo cover".into(),
                device_type: "com.apple.CoreSimulator.SimDeviceType.iPhone-SE-3rd-generation"
                    .into(),
                runtime: "com.apple.CoreSimulator.SimRuntime.iOS-26-3".into(),
            })
        );
        assert_eq!(
            choose(&sims, Some(&runtimes), &inner, None).unwrap(),
            StandIn::Create(NewDevice {
                name: "rig Duo inner".into(),
                device_type: "com.apple.CoreSimulator.SimDeviceType.iPad-mini-A17-Pro".into(),
                runtime: "com.apple.CoreSimulator.SimRuntime.iOS-26-3".into(),
            })
        );
    }

    #[test]
    fn without_a_stand_in_type_the_smallest_of_the_family() {
        let sims = parse_devices(&fixture("simctl-devices.json")).unwrap();
        let (cover, inner) = displays();
        // No runtimes to create from: the replay node, or simctl failing.
        assert_eq!(
            existing_name(choose(&sims, None, &cover, None).unwrap()),
            "iPhone 17 (iOS 26.2)"
        );
        assert_eq!(
            existing_name(choose(&sims, None, &inner, None).unwrap()),
            "iPad Pro 11-inch (M5) (iOS 26.2)"
        );
        let phones_only: Vec<Simulator> = sims
            .into_iter()
            .filter(|s| s.name.starts_with("iPhone"))
            .collect();
        let err = choose(&phones_only, Some(r#"{"runtimes": []}"#), &inner, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("no iPad simulator"), "{err}");
        assert!(err.contains("iPad mini (A17 Pro)"), "{err}");
    }

    #[test]
    fn sizes_by_name() {
        assert!(size_rank("iPhone 13 mini") < size_rank("iPhone 17"));
        assert!(size_rank("iPhone 16e") < size_rank("iPhone 17 Pro"));
        assert!(size_rank("iPhone 17 Pro") < size_rank("iPhone 17 Pro Max"));
        assert!(size_rank("iPad mini (6th generation)") < size_rank("iPad (A16)"));
        assert!(size_rank("iPad Air 11-inch (M3)") < size_rank("iPad Pro 13-inch (M5)"));
    }
}
