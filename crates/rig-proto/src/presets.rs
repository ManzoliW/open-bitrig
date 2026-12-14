//! Device presets: devices rig shows by emulating them with ordinary
//! simulators. Today one, the foldable iPhone Duo, approximated with two
//! simulators whose size classes match its two displays. See
//! docs/decisions/012-duo-emulation.md.
//!
//! The shape follows flutter_device_preview's device specs (MIT): a screen
//! size in points, a pixel ratio, corner radius, and the fold's bounds. The
//! data is written to `app/src/proto/devicePresets.ts` by `cargo test`, so
//! the UI draws the frame from the same numbers rigd picks simulators by.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// `RunStartParams::device` for the iPhone Duo, emulated.
pub const DEVICE_IPHONE_DUO: &str = "iphone-duo";
/// [`DisplaySpec::id`] of the Duo's outer display.
pub const DISPLAY_COVER: &str = "cover";
/// [`DisplaySpec::id`] of the Duo's inner, folding display.
pub const DISPLAY_INNER: &str = "inner";

/// A device rig emulates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DevicePreset {
    /// What `run.start`'s `device` takes, such as `iphone-duo`.
    pub id: String,
    pub name: String,
    /// One line for people on what the emulation covers.
    pub note: String,
    pub displays: Vec<DisplaySpec>,
    pub fold: FoldSpec,
    /// Postures, the default one first.
    pub postures: Vec<PostureSpec>,
}

/// One display of the device, and the simulators that stand in for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DisplaySpec {
    /// `cover` or `inner`.
    pub id: String,
    pub name: String,
    /// Portrait size in points.
    pub width_pt: f64,
    pub height_pt: f64,
    /// Pixels per point.
    pub scale: f64,
    /// `compact` or `regular`, in portrait.
    pub horizontal_size_class: String,
    pub vertical_size_class: String,
    /// The display's corner radius in points.
    pub corner_radius_pt: f64,
    /// `iPhone` or `iPad`: the family of simulator that stands in.
    pub stand_in_family: String,
    /// Simulator device types to stand in, best first, by simctl's name.
    pub stand_ins: Vec<String>,
}

/// Where a display folds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FoldSpec {
    /// The display that folds: `inner`.
    pub display: String,
    /// `vertical`: a book that opens left to right.
    pub axis: String,
    /// Where the hinge is, as a share of the display's width (0.5: centre).
    pub position: f64,
}

/// A way of holding the device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PostureSpec {
    /// Such as `closed` or `open-tall`.
    pub id: String,
    /// Apple's name, such as `Open tall`.
    pub name: String,
    /// The display the app is on in this posture.
    pub display: String,
    /// The hinge's angle: 0 closed, 180 flat.
    pub hinge_deg: f64,
}

fn texts(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn posture(id: &str, name: &str, display: &str, hinge_deg: f64) -> PostureSpec {
    PostureSpec {
        id: id.to_owned(),
        name: name.to_owned(),
        display: display.to_owned(),
        hinge_deg,
    }
}

/// The iPhone Duo (Apple: apple.com/iphone-duo/specs and the HIG's
/// "Designing for iPhone Duo"): a 5.4" cover display of 1398 x 2034 px and
/// a 7.6" inner display whose App Store screenshots are 2007 x 2853 px,
/// both @3x. The cover is compact x regular like an iPhone; the inner
/// display is regular x regular like an iPad, with the hinge at its centre.
pub fn iphone_duo() -> DevicePreset {
    DevicePreset {
        id: DEVICE_IPHONE_DUO.to_owned(),
        name: "iPhone Duo".to_owned(),
        note: "Emulated: layout only. Two simulators with the Duo's size classes; hinge \
               events, ReservedRegion, ArrangementView and side toolbars need Xcode 27.1 on \
               Apple silicon."
            .to_owned(),
        displays: vec![
            DisplaySpec {
                id: DISPLAY_COVER.to_owned(),
                name: "Cover display".to_owned(),
                width_pt: 466.0,
                height_pt: 678.0,
                scale: 3.0,
                horizontal_size_class: "compact".to_owned(),
                vertical_size_class: "regular".to_owned(),
                corner_radius_pt: 48.0,
                stand_in_family: "iPhone".to_owned(),
                stand_ins: texts(&["iPhone SE (3rd generation)", "iPhone 16e", "iPhone 13 mini"]),
            },
            DisplaySpec {
                id: DISPLAY_INNER.to_owned(),
                name: "Inner display".to_owned(),
                width_pt: 669.0,
                height_pt: 951.0,
                scale: 3.0,
                horizontal_size_class: "regular".to_owned(),
                vertical_size_class: "regular".to_owned(),
                corner_radius_pt: 40.0,
                stand_in_family: "iPad".to_owned(),
                stand_ins: texts(&[
                    "iPad mini (A17 Pro)",
                    "iPad mini (6th generation)",
                    "iPad (A16)",
                ]),
            },
        ],
        fold: FoldSpec {
            display: DISPLAY_INNER.to_owned(),
            axis: "vertical".to_owned(),
            position: 0.5,
        },
        postures: vec![
            posture("open-tall", "Open tall", DISPLAY_INNER, 180.0),
            posture("partially-folded", "Partially folded", DISPLAY_INNER, 120.0),
            posture("closed", "Closed", DISPLAY_COVER, 0.0),
            posture("tent", "Tent", DISPLAY_COVER, 0.0),
        ],
    }
}

/// Every preset, for clients.
pub fn device_presets() -> Vec<DevicePreset> {
    vec![iphone_duo()]
}

impl DevicePreset {
    pub fn display(&self, id: &str) -> Option<&DisplaySpec> {
        self.displays.iter().find(|d| d.id == id)
    }
}

/// The preset `run.start`'s `device` names, any case.
pub fn find_preset(id: &str) -> Option<DevicePreset> {
    device_presets()
        .into_iter()
        .find(|p| p.id.eq_ignore_ascii_case(id.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duo_numbers_match_apples_pixels() {
        let duo = iphone_duo();
        let cover = duo.display(DISPLAY_COVER).unwrap();
        assert_eq!((cover.width_pt * cover.scale).round(), 1398.0);
        assert_eq!((cover.height_pt * cover.scale).round(), 2034.0);
        let inner = duo.display(DISPLAY_INNER).unwrap();
        assert_eq!((inner.width_pt * inner.scale).round(), 2007.0);
        assert_eq!((inner.height_pt * inner.scale).round(), 2853.0);
        assert_eq!(duo.postures[0].id, "open-tall", "the default when unfolded");
        assert!(find_preset("iPhone-Duo").is_some());
        assert!(find_preset("pixel-fold").is_none());
    }

    /// Writes `devicePresets.ts` next to the ts-rs types, for the UI.
    #[test]
    fn export_presets() {
        let cfg = ts_rs::Config::from_env();
        let json = serde_json::to_string_pretty(&device_presets()).unwrap();
        let text = format!(
            "// Generated by rig-proto (src/presets.rs) during `cargo test`. Do not edit.\n\n\
             import type {{ DevicePreset }} from \"./DevicePreset\";\n\n\
             export const DEVICE_PRESETS: DevicePreset[] = {json};\n"
        );
        std::fs::create_dir_all(cfg.out_dir()).unwrap();
        std::fs::write(cfg.out_dir().join("devicePresets.ts"), text).unwrap();
    }
}
