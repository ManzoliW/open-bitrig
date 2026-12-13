//! `xcodebuild -showdestinations`: where a scheme can be built, and the
//! default rig picks when none is asked for.
//!
//! The output is text, one `{ key:value, ... }` line per destination, under
//! "Available destinations" and "Ineligible destinations" headings.

use std::collections::BTreeMap;

/// One available destination's fields: `platform`, `name`, `id`, `arch`...
pub type Destination = BTreeMap<String, String>;

/// The destinations listed as available.
pub fn parse_available(text: &str) -> Vec<Destination> {
    let mut available = false;
    let mut found = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("Available destinations") {
            available = true;
        } else if line.starts_with("Ineligible destinations") {
            available = false;
        } else if available
            && let Some(body) = line.strip_prefix('{').and_then(|l| l.strip_suffix('}'))
        {
            let fields = body
                .split(", ")
                .filter_map(|field| field.split_once(':'))
                .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
                .collect();
            found.push(fields);
        }
    }
    found
}

/// The default destination: any iOS simulator if the iOS platform is
/// installed, else a simulator device, else this Mac, else the first one.
fn field<'a>(d: &'a Destination, key: &str) -> &'a str {
    d.get(key).map(String::as_str).unwrap_or("")
}

pub fn choose(available: &[Destination]) -> Option<String> {
    let ios_sim = |d: &&Destination| field(d, "platform") == "iOS Simulator";
    if available
        .iter()
        .filter(ios_sim)
        .any(|d| field(d, "id").contains("placeholder"))
    {
        return Some("generic/platform=iOS Simulator".to_owned());
    }
    if let Some(device) = available.iter().find(ios_sim) {
        return Some(format!("id={}", field(device, "id")));
    }
    if let Some(mac) = available
        .iter()
        .find(|d| field(d, "platform") == "macOS" && !field(d, "id").is_empty())
    {
        return Some(match field(mac, "arch") {
            "" => "platform=macOS".to_owned(),
            arch => format!("platform=macOS,arch={arch}"),
        });
    }
    available
        .iter()
        .find(|d| !field(d, "id").is_empty())
        .map(|d| format!("id={}", field(d, "id")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_only_machine_builds_for_the_mac() {
        let text = include_str!("../fixtures/showdestinations-mac-only.txt");
        let available = parse_available(text);
        assert_eq!(available.len(), 2, "{available:?}");
        assert_eq!(available[0]["name"], "My Mac");
        let chosen = choose(&available).unwrap();
        assert!(chosen.starts_with("platform=macOS,arch="), "{chosen}");
    }

    #[test]
    fn prefers_any_ios_simulator() {
        let text = "\tAvailable destinations for the \"App\" scheme:\n\
            \t\t{ platform:macOS, arch:arm64, id:0000-1, name:My Mac }\n\
            \t\t{ platform:iOS Simulator, id:dvtdevice-DVTiOSDeviceSimulatorPlaceholder-iphonesimulator:placeholder, name:Any iOS Simulator Device }\n\
            \t\t{ platform:iOS Simulator, arch:arm64, id:ABCD, OS:26.2, name:iPhone 17 }\n\
            \n\tIneligible destinations for the \"App\" scheme:\n\
            \t\t{ platform:watchOS, name:Any watchOS Device, error:watchOS 26.2 is not installed. }\n";
        let available = parse_available(text);
        assert_eq!(available.len(), 3);
        assert_eq!(
            choose(&available).as_deref(),
            Some("generic/platform=iOS Simulator")
        );
        assert_eq!(choose(&available[2..]).as_deref(), Some("id=ABCD"));
        assert_eq!(choose(&[]), None);
    }
}
