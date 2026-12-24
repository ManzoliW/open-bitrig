//! iOS checks: the app targets of an Xcode project.

use std::path::{Path, PathBuf};

use super::pbxproj::{Project, Setting, Target, is_true};
use super::plist::{Node, Value, parse_xml};
use super::source::{Lang, Source, is_placeholder, local_url, read_text, shorten};
use super::{AuditSeverity, Findings, PLATFORM_IOS, is_placeholder_id, named_file};

/// Uploads must target this iOS version or later, since 9 September 2026.
const MIN_IOS: u32 = 13;
/// The same from April 2027.
const NEXT_MIN_IOS: u32 = 15;

/// An API that crashes the app unless Info.plist says why it is used: code
/// that calls it, and the keys of which one is enough.
struct Protected {
    what: &'static str,
    keys: &'static [&'static str],
    calls: &'static [&'static str],
}

const PROTECTED: [Protected; 17] = [
    Protected {
        what: "the camera",
        keys: &["NSCameraUsageDescription"],
        calls: &[
            "AVCaptureDevice.requestAccess(for:.video",
            "AVCaptureDevice.default(for:.video",
            "requestAccessForMediaType:AVMediaTypeVideo",
            "defaultDeviceWithMediaType:AVMediaTypeVideo",
            ".sourceType=.camera",
            "UIImagePickerControllerSourceTypeCamera",
            "VNDocumentCameraViewController(",
            "DataScannerViewController(",
            "ARWorldTrackingConfiguration(",
            "ARFaceTrackingConfiguration(",
        ],
    },
    Protected {
        what: "the microphone",
        keys: &["NSMicrophoneUsageDescription"],
        calls: &[
            "AVCaptureDevice.requestAccess(for:.audio",
            "AVCaptureDevice.default(for:.audio",
            "requestAccessForMediaType:AVMediaTypeAudio",
            ".requestRecordPermission",
            "AVAudioRecorder(",
        ],
    },
    Protected {
        what: "the photo library",
        keys: &["NSPhotoLibraryUsageDescription"],
        calls: &[
            "PHPhotoLibrary.requestAuthorization(for:.readWrite",
            "PHPhotoLibrary.requestAuthorization{",
            "PHPhotoLibrary.requestAuthorization({",
            "PHPhotoLibrary requestAuthorization:",
            "PHAsset.fetchAssets(",
        ],
    },
    Protected {
        what: "adding to the photo library",
        keys: &[
            "NSPhotoLibraryAddUsageDescription",
            "NSPhotoLibraryUsageDescription",
        ],
        calls: &[
            "PHPhotoLibrary.requestAuthorization(for:.addOnly",
            "UIImageWriteToSavedPhotosAlbum(",
            "UISaveVideoAtPathToSavedPhotosAlbum(",
        ],
    },
    Protected {
        what: "the location",
        keys: &["NSLocationWhenInUseUsageDescription"],
        calls: &[
            ".requestWhenInUseAuthorization(",
            " requestWhenInUseAuthorization]",
        ],
    },
    Protected {
        what: "the location in the background",
        keys: &["NSLocationAlwaysAndWhenInUseUsageDescription"],
        calls: &[
            ".requestAlwaysAuthorization(",
            " requestAlwaysAuthorization]",
        ],
    },
    Protected {
        what: "the contacts",
        keys: &["NSContactsUsageDescription"],
        calls: &["CNContactStore(", "CNContactStore alloc"],
    },
    Protected {
        what: "tracking",
        keys: &["NSUserTrackingUsageDescription"],
        calls: &[
            "ATTrackingManager.requestTrackingAuthorization",
            "requestTrackingAuthorizationWithCompletionHandler:",
        ],
    },
    Protected {
        what: "the calendar",
        keys: &[
            "NSCalendarsFullAccessUsageDescription",
            "NSCalendarsWriteOnlyAccessUsageDescription",
            "NSCalendarsUsageDescription",
        ],
        calls: &[
            ".requestFullAccessToEvents",
            ".requestWriteOnlyAccessToEvents",
            ".requestAccess(to:.event",
        ],
    },
    Protected {
        what: "the reminders",
        keys: &[
            "NSRemindersFullAccessUsageDescription",
            "NSRemindersUsageDescription",
        ],
        calls: &[
            ".requestFullAccessToReminders",
            ".requestAccess(to:.reminder",
        ],
    },
    Protected {
        what: "Face ID",
        keys: &["NSFaceIDUsageDescription"],
        calls: &[
            ".deviceOwnerAuthenticationWithBiometrics",
            "LAPolicyDeviceOwnerAuthenticationWithBiometrics",
        ],
    },
    Protected {
        what: "Bluetooth",
        keys: &["NSBluetoothAlwaysUsageDescription"],
        calls: &[
            "CBCentralManager(",
            "CBPeripheralManager(",
            "CBCentralManager alloc",
            "CBPeripheralManager alloc",
        ],
    },
    Protected {
        what: "speech recognition",
        keys: &["NSSpeechRecognitionUsageDescription"],
        calls: &["SFSpeechRecognizer.requestAuthorization"],
    },
    Protected {
        what: "motion and fitness data",
        keys: &["NSMotionUsageDescription"],
        calls: &["CMPedometer(", "CMMotionActivityManager("],
    },
    Protected {
        what: "health data",
        keys: &[
            "NSHealthShareUsageDescription",
            "NSHealthUpdateUsageDescription",
        ],
        calls: &[".requestAuthorization(toShare:"],
    },
    Protected {
        what: "HomeKit",
        keys: &["NSHomeKitUsageDescription"],
        calls: &["HMHomeManager("],
    },
    Protected {
        what: "the media library",
        keys: &["NSAppleMusicUsageDescription"],
        calls: &[
            "MPMediaLibrary.requestAuthorization",
            "MusicAuthorization.request(",
        ],
    },
];

/// Apple's required-reason APIs: the category's name in a privacy manifest
/// and code that surely uses it. Names an app may well use for something
/// else (`stat`, `creationDate`, `systemSize`) are only matched in full.
const REASONS: [(&str, &[&str]); 5] = [
    (
        "NSPrivacyAccessedAPICategoryUserDefaults",
        &["UserDefaults.standard", "UserDefaults(", "NSUserDefaults"],
    ),
    (
        "NSPrivacyAccessedAPICategoryFileTimestamp",
        &[
            "FileAttributeKey.creationDate",
            "FileAttributeKey.modificationDate",
            "NSFileCreationDate",
            "NSFileModificationDate",
            ".contentModificationDateKey",
            ".creationDateKey",
            "NSURLContentModificationDateKey",
            "NSURLCreationDateKey",
            "getattrlist(",
            "getattrlistbulk(",
            "fstatat(",
        ],
    ),
    (
        "NSPrivacyAccessedAPICategorySystemBootTime",
        &[
            "ProcessInfo.processInfo.systemUptime",
            "NSProcessInfo.processInfo.systemUptime",
            "mach_absolute_time(",
        ],
    ),
    (
        "NSPrivacyAccessedAPICategoryDiskSpace",
        &[
            ".volumeAvailableCapacityKey",
            ".volumeAvailableCapacityForImportantUsageKey",
            ".volumeAvailableCapacityForOpportunisticUsageKey",
            ".volumeTotalCapacityKey",
            "FileAttributeKey.systemFreeSize",
            "FileAttributeKey.systemSize",
            "NSFileSystemFreeSize",
            "NSFileSystemSize",
            "statvfs(",
        ],
    ),
    (
        "NSPrivacyAccessedAPICategoryActiveKeyboards",
        &["UITextInputMode.activeInputModes"],
    ),
];

/// Checks the app targets of the project at `file` (`project.pbxproj`).
pub(super) fn audit(file: &Path, findings: &mut Findings<'_>) {
    let Some(project) = Project::read(file) else {
        findings.unverified(
            PLATFORM_IOS,
            "the project",
            "rig cannot read it",
            at(file, None),
        );
        return;
    };
    let mut any = false;
    for target in project.apps() {
        match is_ios(&target) {
            Some(true) => {
                any = true;
                findings.app(PLATFORM_IOS, &target.name);
                App::new(&target).check(findings);
            }
            Some(false) => {}
            None => {
                any = true;
                findings.unverified(
                    PLATFORM_IOS,
                    &format!("the target {}", target.name),
                    "its platform is not set in the project file, so it was not checked",
                    at(file, None),
                );
            }
        }
    }
    if !any {
        findings.info(
            "ios.no-app",
            "this Xcode project has no iOS app target; only iOS apps are checked",
            "Audit the folder of the iOS app.",
            at(file, None),
        );
    }
}

fn at(file: &Path, line: Option<u32>) -> Option<(&Path, Option<u32>)> {
    Some((file, line))
}

/// Whether the target builds for iPhone or iPad.
fn is_ios(target: &Target<'_>) -> Option<bool> {
    let value = |name: &str| match target.setting(name) {
        Setting::Set(value, _) => Some(value),
        Setting::Missing => None,
        Setting::Unknown(_) => target
            .written(name)
            .filter(|v| !v.contains('$'))
            .map(str::to_owned),
    };
    if let Some(platforms) = value("SUPPORTED_PLATFORMS") {
        return Some(platforms.split_whitespace().any(|p| p == "iphoneos"));
    }
    match value("SDKROOT") {
        Some(sdk) if sdk != "auto" => Some(sdk.starts_with("iphoneos")),
        _ => value("IPHONEOS_DEPLOYMENT_TARGET").map(|_| true),
    }
}

/// The Info.plist an app ships with.
enum Info {
    /// The file (if there is one) and its contents, and whether Xcode adds
    /// the `INFOPLIST_KEY_` settings.
    Known {
        file: Option<(PathBuf, Node)>,
        generated: bool,
    },
    Unknown(String),
}

/// One Info.plist value.
enum Entry {
    /// The text (`YES` or `NO` for flags), the file it is in, and its line.
    Text(String, PathBuf, Option<u32>),
    /// Set to something that is not text, such as a dictionary.
    Other,
    Missing,
    Unknown(String),
}

struct App<'a> {
    target: &'a Target<'a>,
    info: Info,
    sources: Vec<(PathBuf, Source)>,
}

impl<'a> App<'a> {
    fn new(target: &'a Target<'a>) -> Self {
        let sources = target
            .files()
            .iter()
            .filter_map(|path| {
                let lang = Lang::of(path)?;
                Some((path.clone(), Source::parse(&read_text(path)?, lang)))
            })
            .collect();
        Self {
            target,
            info: read_info(target),
            sources,
        }
    }

    fn project_file(&self) -> &Path {
        &self.target.project.file
    }

    /// Where a missing Info.plist value belongs.
    fn info_place(&self) -> &Path {
        match &self.info {
            Info::Known {
                file: Some((path, _)),
                ..
            } => path,
            _ => self.project_file(),
        }
    }

    /// The first use of any of `patterns` in the app's sources.
    fn find(&self, patterns: &[&str]) -> Option<(&Path, u32)> {
        self.sources.iter().find_map(|(path, source)| {
            let line = patterns.iter().filter_map(|p| source.find(p)).min()?;
            Some((path.as_path(), line))
        })
    }

    fn entry(&self, key: &str) -> Entry {
        // Xcode fills these from build settings of other names.
        let setting = match key {
            "CFBundleShortVersionString" => "MARKETING_VERSION".to_owned(),
            "CFBundleVersion" => "CURRENT_PROJECT_VERSION".to_owned(),
            "CFBundleIdentifier" => "PRODUCT_BUNDLE_IDENTIFIER".to_owned(),
            key => format!("INFOPLIST_KEY_{key}"),
        };
        let (file, generated) = match &self.info {
            Info::Known { file, generated } => (file.as_ref(), *generated),
            Info::Unknown(why) => return Entry::Unknown(why.clone()),
        };
        // A setting wins over the file.
        if generated {
            match self.target.setting(&setting) {
                Setting::Set(value, line) => {
                    return Entry::Text(value, self.project_file().to_owned(), line);
                }
                Setting::Unknown(why) => return Entry::Unknown(why),
                Setting::Missing => {}
            }
        }
        let Some((path, plist)) = file else {
            return Entry::Missing;
        };
        let Some(node) = plist.get(key) else {
            return Entry::Missing;
        };
        match &node.value {
            Value::String(text) => match self.target.expand(text) {
                Some(value) => Entry::Text(value, path.clone(), Some(node.line)),
                None if text.trim() == format!("$({setting})") => {
                    match self.target.setting(&setting) {
                        Setting::Missing => Entry::Missing,
                        Setting::Unknown(why) => Entry::Unknown(why),
                        Setting::Set(..) => Entry::Unknown(format!("it is set to `{text}`")),
                    }
                }
                None => Entry::Unknown(format!("it is set to `{text}`")),
            },
            Value::Bool(b) => Entry::Text(
                if *b { "YES" } else { "NO" }.to_owned(),
                path.clone(),
                Some(node.line),
            ),
            Value::Array(_) | Value::Dict(_) => Entry::Other,
        }
    }

    fn check(&self, findings: &mut Findings<'_>) {
        self.identity(findings);
        self.deployment_target(findings);
        self.icon(findings);
        self.usage_descriptions(findings);
        self.privacy_manifest(findings);
        self.network_and_export(findings);
        self.entitlements(findings);
        self.text(findings);
    }

    fn identity(&self, findings: &mut Findings<'_>) {
        // App Store Connect reads at most three numbers of a version; a
        // build number may have more, which it ignores.
        for (id, key, what, setting, example, most) in [
            (
                "ios.version",
                "CFBundleShortVersionString",
                "the marketing version",
                "MARKETING_VERSION",
                "1.0.0",
                3,
            ),
            (
                "ios.build-number",
                "CFBundleVersion",
                "the build number",
                "CURRENT_PROJECT_VERSION",
                "1",
                usize::MAX,
            ),
        ] {
            let fix =
                format!("Set {setting} (Xcode: target, General, Identity), such as `{example}`.");
            match self.entry(key) {
                Entry::Text(value, file, line) if value.is_empty() => {
                    findings.error(id, format!("{what} ({key}) is empty"), fix, at(&file, line))
                }
                Entry::Text(value, file, line) => {
                    let numbers = value.split('.').all(|p| {
                        !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit())
                    });
                    if !numbers || value.split('.').count() > most {
                        findings.error(
                            id,
                            format!("{what} `{value}` is not made of numbers separated by periods, as {key} must be"),
                            fix,
                            at(&file, line),
                        );
                    }
                }
                Entry::Missing => findings.error(
                    id,
                    format!("{what} ({key}) is not set"),
                    fix,
                    at(self.info_place(), None),
                ),
                Entry::Other => {}
                Entry::Unknown(why) => {
                    findings.unverified(PLATFORM_IOS, what, &why, at(self.info_place(), None));
                }
            }
        }

        let fix = "Set PRODUCT_BUNDLE_IDENTIFIER to an ID under a domain you own, such as `com.acme.myapp`.";
        // Xcode refuses to build when the two differ, so the setting counts.
        let id = match self.target.setting("PRODUCT_BUNDLE_IDENTIFIER") {
            Setting::Set(id, line) => Entry::Text(id, self.project_file().to_owned(), line),
            Setting::Unknown(why) => Entry::Unknown(why),
            Setting::Missing => self.entry("CFBundleIdentifier"),
        };
        match id {
            Entry::Text(id, file, line) if !id.is_empty() => {
                let valid = id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
                if !valid {
                    findings.error(
                        "ios.bundle-id",
                        format!("the bundle ID `{id}` has characters other than letters, digits, hyphens and periods"),
                        fix,
                        at(&file, line),
                    );
                } else if is_placeholder_id(&id) {
                    findings.warning(
                        "ios.bundle-id",
                        format!("the bundle ID `{id}` is a placeholder; it cannot change after the first upload"),
                        fix,
                        at(&file, line),
                    );
                }
            }
            Entry::Unknown(why) => findings.unverified(
                PLATFORM_IOS,
                "the bundle ID",
                &why,
                at(self.project_file(), None),
            ),
            Entry::Text(..) | Entry::Other | Entry::Missing => findings.error(
                "ios.bundle-id",
                "the bundle ID is not set",
                fix,
                at(self.project_file(), None),
            ),
        }
    }

    fn deployment_target(&self, findings: &mut Findings<'_>) {
        let file = self.project_file();
        let (value, line) = match self.target.setting("IPHONEOS_DEPLOYMENT_TARGET") {
            Setting::Set(value, line) => (value, line),
            Setting::Missing => {
                let why = "IPHONEOS_DEPLOYMENT_TARGET is not set, so it is the default of the Xcode that builds it";
                findings.unverified(PLATFORM_IOS, "the deployment target", why, at(file, None));
                return;
            }
            Setting::Unknown(why) => {
                findings.unverified(PLATFORM_IOS, "the deployment target", &why, at(file, None));
                return;
            }
        };
        let Some(major) = value.split('.').next().and_then(|v| v.parse::<u32>().ok()) else {
            return;
        };
        let fix = format!("Set IPHONEOS_DEPLOYMENT_TARGET to {NEXT_MIN_IOS}.0 or later.");
        if major < MIN_IOS {
            findings.error(
                "ios.deployment-target",
                format!(
                    "the app targets iOS {value}, but uploads must target iOS {MIN_IOS} or later"
                ),
                fix,
                at(file, line),
            );
        } else if major < NEXT_MIN_IOS {
            findings.warning(
                "ios.deployment-target",
                format!("the app targets iOS {value}, but from April 2027 uploads must target iOS {NEXT_MIN_IOS} or later"),
                fix,
                at(file, line),
            );
        }
    }

    fn icon(&self, findings: &mut Findings<'_>) {
        const FIX: &str = "Add a 1024x1024 image to the app icon in the asset catalog and name the icon in ASSETCATALOG_COMPILER_APPICON_NAME.";
        let file = self.project_file();
        let has = |ext: &str, name: Option<&str>| {
            self.target.files().iter().find(|f| {
                f.ancestors().skip(1).any(|dir| {
                    dir.extension().is_some_and(|x| x == ext)
                        && name.is_none_or(|n| dir.file_stem().is_some_and(|s| s == n))
                })
            })
        };
        let (name, line) = match self.target.setting("ASSETCATALOG_COMPILER_APPICON_NAME") {
            Setting::Set(name, line) if !name.is_empty() => (name, line),
            Setting::Unknown(why) => {
                findings.unverified(PLATFORM_IOS, "the app icon", &why, at(file, None));
                return;
            }
            Setting::Set(..) | Setting::Missing => {
                // Icons listed by hand, as before asset catalogs.
                for key in [
                    "CFBundleIcons",
                    "CFBundleIconFiles",
                    "CFBundleIconFile",
                    "CFBundleIconName",
                ] {
                    if !matches!(self.entry(key), Entry::Missing) {
                        let why = format!("Info.plist lists it under {key}");
                        findings.unverified(
                            PLATFORM_IOS,
                            "the app icon",
                            &why,
                            at(self.info_place(), None),
                        );
                        return;
                    }
                }
                let message = if has("appiconset", None).or(has("icon", None)).is_some() {
                    "the app has icon files, but ASSETCATALOG_COMPILER_APPICON_NAME does not name the one to use"
                } else {
                    "the app has no app icon"
                };
                findings.error("ios.icon", message, FIX, at(file, None));
                return;
            }
        };
        // An Icon Composer file holds every size.
        if has("icon", Some(&name)).is_some() {
            return;
        }
        let set = self.target.files().iter().find(|f| {
            f.file_name().is_some_and(|n| n == "Contents.json")
                && f.parent().is_some_and(|dir| {
                    dir.extension().is_some_and(|x| x == "appiconset")
                        && dir.file_stem().is_some_and(|s| s == name.as_str())
                })
        });
        let Some(contents) = set else {
            findings.error(
                "ios.icon",
                format!("the app icon `{name}` is not in the target's asset catalogs"),
                FIX,
                at(file, line),
            );
            return;
        };
        match store_icon(contents) {
            StoreIcon::Good => {}
            StoreIcon::Bad(why) => findings.error(
                "ios.icon",
                format!("the app icon `{name}` {why}"),
                FIX,
                at(contents, None),
            ),
            StoreIcon::Unknown => findings.unverified(
                PLATFORM_IOS,
                "the app icon",
                "rig cannot read its Contents.json",
                at(contents, None),
            ),
        }
    }

    fn usage_descriptions(&self, findings: &mut Findings<'_>) {
        for api in &PROTECTED {
            let Some((file, line)) = self.find(api.calls) else {
                continue;
            };
            let mut unknown = None;
            let mut set = false;
            for key in api.keys {
                match self.entry(key) {
                    // An empty one is reported below.
                    Entry::Text(..) | Entry::Other => set = true,
                    Entry::Missing => {}
                    Entry::Unknown(why) => unknown = Some(why),
                }
            }
            if set {
                continue;
            }
            let key = api.keys[0];
            if let Some(why) = unknown {
                findings.unverified(PLATFORM_IOS, key, &why, at(file, Some(line)));
            } else {
                findings.error(
                    "ios.usage-description",
                    format!("the app uses {} here, but its Info.plist has no {key}: iOS ends the app when it asks", api.what),
                    format!("Add {key} (build setting INFOPLIST_KEY_{key}, or Info.plist) with a sentence that tells the user why."),
                    at(file, Some(line)),
                );
            }
        }
        // Descriptions that are there but say nothing. Templates (React
        // Native's) ship empty ones for APIs the app never asks for.
        for (key, file, line) in self.described() {
            let Entry::Text(text, ..) = self.entry(&key) else {
                continue;
            };
            let problem = if text.trim().is_empty() {
                "is empty".to_owned()
            } else if is_placeholder(&text) {
                format!("is a placeholder (`{}`)", shorten(&text))
            } else {
                continue;
            };
            let used = PROTECTED
                .iter()
                .any(|p| p.keys.contains(&key.as_str()) && self.find(p.calls).is_some());
            let severity = if used {
                AuditSeverity::Error
            } else {
                AuditSeverity::Warning
            };
            findings.add(
                severity,
                "ios.usage-description",
                format!("{key} {problem}"),
                "Say why the app needs it, in a sentence users see when iOS asks them; remove the key if the app never asks.",
                at(&file, line),
            );
        }
    }

    /// The usage descriptions the app has, and where.
    fn described(&self) -> Vec<(String, PathBuf, Option<u32>)> {
        let mut keys: Vec<String> = PROTECTED
            .iter()
            .flat_map(|p| p.keys)
            .map(|k| (*k).to_owned())
            .collect();
        if let Info::Known {
            file: Some((_, plist)),
            ..
        } = &self.info
        {
            keys.extend(
                plist
                    .dict()
                    .into_iter()
                    .flat_map(|d| d.keys())
                    .filter(|k| k.ends_with("UsageDescription"))
                    .cloned(),
            );
        }
        keys.sort_unstable();
        keys.dedup();
        keys.into_iter()
            .filter_map(|key| match self.entry(&key) {
                Entry::Text(_, file, line) => Some((key, file, line)),
                _ => None,
            })
            .collect()
    }

    fn privacy_manifest(&self, findings: &mut Findings<'_>) {
        const NAME: &str = "PrivacyInfo.xcprivacy";
        let used: Vec<(&str, &Path, u32)> = REASONS
            .iter()
            .filter_map(|(category, calls)| {
                let (file, line) = self.find(calls)?;
                Some((*category, file, line))
            })
            .collect();
        let Some(&(_, file, line)) = used.first() else {
            return;
        };
        let short = |c: &str| {
            c.trim_start_matches("NSPrivacyAccessedAPICategory")
                .to_owned()
        };
        let manifest = self
            .target
            .files()
            .iter()
            .find(|f| f.file_name().is_some_and(|n| n == NAME));
        let Some(manifest) = manifest else {
            let names: Vec<String> = used.iter().map(|(c, ..)| short(c)).collect();
            findings.error(
                "ios.privacy-manifest",
                format!("the app uses required-reason APIs ({}), first here, but the target has no {NAME}: App Store Connect refuses such uploads", names.join(", ")),
                format!("Add {NAME} to the target (Xcode: New File, App Privacy) and list each category with a reason under NSPrivacyAccessedAPITypes."),
                at(file, Some(line)),
            );
            return;
        };
        let Some(plist) = read_text(manifest).and_then(|t| parse_xml(&t)) else {
            findings.unverified(
                PLATFORM_IOS,
                "the privacy manifest",
                "rig cannot read it",
                at(manifest, None),
            );
            return;
        };
        let declared = |category: &str| match plist.get("NSPrivacyAccessedAPITypes") {
            Some(Node {
                value: Value::Array(types),
                ..
            }) => types.iter().any(|t| {
                t.text("NSPrivacyAccessedAPIType") == Some(category)
                    && !t.list("NSPrivacyAccessedAPITypeReasons").is_empty()
            }),
            _ => false,
        };
        for (category, file, line) in used {
            if !declared(category) {
                findings.error(
                    "ios.privacy-manifest",
                    format!("the app uses a required-reason API here ({}), but {NAME} gives no reason for it: App Store Connect refuses such uploads", short(category)),
                    format!("Add {category} with a reason that fits to NSPrivacyAccessedAPITypes in {NAME}."),
                    at(file, Some(line)),
                );
            }
        }
    }

    fn network_and_export(&self, findings: &mut Findings<'_>) {
        if let Info::Known {
            file: Some((path, plist)),
            ..
        } = &self.info
        {
            let ats = plist.get("NSAppTransportSecurity");
            let all = ats.and_then(|a| a.get("NSAllowsArbitraryLoads"));
            // iOS ignores the key next to one of the narrower ones.
            let narrowed = [
                "NSAllowsArbitraryLoadsInWebContent",
                "NSAllowsArbitraryLoadsForMedia",
                "NSAllowsLocalNetworking",
            ]
            .iter()
            .any(|k| ats.is_some_and(|a| a.get(k).is_some()));
            if let Some(all) = all.filter(|n| is_true(n) && !narrowed) {
                findings.warning(
                    "ios.arbitrary-loads",
                    "NSAllowsArbitraryLoads turns off App Transport Security for every server; App Review asks for a justification",
                    "Remove it and use HTTPS, or list the servers that need it under NSExceptionDomains.",
                    at(path, Some(all.line)),
                );
            }
        }
        // An App Clip is part of its app's build, which answers for it.
        if !self.target.clip
            && matches!(self.entry("ITSAppUsesNonExemptEncryption"), Entry::Missing)
        {
            findings.warning(
                "ios.export-compliance",
                "ITSAppUsesNonExemptEncryption is not set, so App Store Connect asks about encryption for every build and holds it until you answer",
                "Set INFOPLIST_KEY_ITSAppUsesNonExemptEncryption (or the Info.plist key) to NO if the app uses no encryption or only exempt kinds, such as HTTPS.",
                at(self.info_place(), None),
            );
        }
    }

    fn entitlements(&self, findings: &mut Findings<'_>) {
        let Setting::Set(path, line) = self.target.setting("CODE_SIGN_ENTITLEMENTS") else {
            return;
        };
        if path.is_empty() {
            return;
        }
        let read = named_file(&self.target.project.dir, path)
            .and_then(|file| Some((parse_xml(&read_text(&file)?)?, file)));
        let Some((plist, file)) = read else {
            findings.unverified(
                PLATFORM_IOS,
                "the entitlements",
                "rig cannot read the file CODE_SIGN_ENTITLEMENTS names",
                at(self.project_file(), line),
            );
            return;
        };
        if let Some(node) = plist.get("get-task-allow").filter(|n| is_true(n)) {
            findings.error(
                "ios.get-task-allow",
                "get-task-allow lets a debugger attach; App Store Connect refuses builds signed with it",
                "Remove get-task-allow from the Release entitlements; Xcode adds it to debug builds itself.",
                at(&file, Some(node.line)),
            );
        }
    }

    fn text(&self, findings: &mut Findings<'_>) {
        for (path, source) in &self.sources {
            for (line, url) in source.local_urls() {
                report_local_url(findings, "ios", path, line, &url);
            }
            for (line, text) in source.placeholders() {
                report_placeholder(findings, "ios", path, line, &text);
            }
        }
        for path in self.target.files() {
            let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("");
            if !["strings", "xcstrings"].contains(&ext) {
                continue;
            }
            let Some(text) = read_text(path) else {
                continue;
            };
            for (line, value) in shown_strings(ext, &text) {
                if is_placeholder(&value) {
                    report_placeholder(findings, "ios", path, line, &shorten(&value));
                }
                if let Some(url) = local_url(&value) {
                    report_local_url(findings, "ios", path, line, &url);
                }
            }
        }
    }
}

pub(super) fn report_local_url(
    findings: &mut Findings<'_>,
    platform: &str,
    path: &Path,
    line: u32,
    url: &str,
) {
    let guard = if platform == PLATFORM_IOS {
        "`#if DEBUG`"
    } else {
        "`BuildConfig.DEBUG`"
    };
    findings.warning(
        &format!("{platform}.local-url"),
        format!(
            "`{url}` is this machine or a private network: users and reviewers cannot reach it"
        ),
        format!("Use the public server in release builds; keep this address behind {guard}."),
        at(path, Some(line)),
    );
}

pub(super) fn report_placeholder(
    findings: &mut Findings<'_>,
    platform: &str,
    path: &Path,
    line: u32,
    text: &str,
) {
    findings.warning(
        &format!("{platform}.placeholder-text"),
        format!("placeholder text in the app: `{text}`"),
        "Replace it with the final text; review can reject an app with placeholder content.",
        at(path, Some(line)),
    );
}

fn read_info(target: &Target<'_>) -> Info {
    let generated = match target.setting("GENERATE_INFOPLIST_FILE") {
        Setting::Unknown(why) => return Info::Unknown(why),
        setting => setting.is_yes(),
    };
    let file = match target.setting("INFOPLIST_FILE") {
        Setting::Set(path, _) if !path.is_empty() => {
            let read = named_file(&target.project.dir, &path)
                .and_then(|file| Some((parse_xml(&read_text(&file)?)?, file)));
            match read {
                Some((plist, file)) => Some((file, plist)),
                None => {
                    let name = path.rsplit(['/', '\\']).next().unwrap_or(&path);
                    return Info::Unknown(format!("rig cannot read {name}"));
                }
            }
        }
        Setting::Unknown(why) => return Info::Unknown(format!("INFOPLIST_FILE: {why}")),
        Setting::Set(..) | Setting::Missing if !generated => {
            return Info::Unknown("the target names no Info.plist".to_owned());
        }
        Setting::Set(..) | Setting::Missing => None,
    };
    Info::Known { file, generated }
}

enum StoreIcon {
    Good,
    /// What is wrong, after "the app icon `X` ...".
    Bad(String),
    Unknown,
}

/// Checks the 1024 px image of an `.appiconset`.
fn store_icon(contents: &Path) -> StoreIcon {
    let json = read_text(contents).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let Some(json) = json else {
        return StoreIcon::Unknown;
    };
    let images = json["images"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let store = images.iter().filter(|image| {
        image["size"] == "1024x1024"
            && image.get("appearances").is_none()
            && (image["idiom"] == "ios-marketing"
                || (image["idiom"] == "universal"
                    && image.get("platform").is_none_or(|p| p == "ios")))
    });
    let mut file = None;
    for image in store {
        if let Some(name) = image["filename"].as_str().filter(|n| !n.is_empty()) {
            file = Some(name);
        }
    }
    let Some(name) = file else {
        return StoreIcon::Bad("has no 1024x1024 image".to_owned());
    };
    let path = contents.parent().and_then(|dir| named_file(dir, name));
    let Some(path) = path.filter(|p| p.is_file()) else {
        return StoreIcon::Bad(format!("names the image {name}, which does not exist"));
    };
    match png_size(&path) {
        Some((w, h)) if (w, h) != (1024, 1024) => {
            StoreIcon::Bad(format!("must be 1024x1024, but {name} is {w}x{h}"))
        }
        _ => StoreIcon::Good,
    }
}

/// A PNG's width and height, from its header.
fn png_size(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut head = [0; 24];
    std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    if !head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let number =
        |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    Some((number(16), number(20)))
}

/// Strings users see in a localization file, with their lines. Storyboards
/// are left out: their sample text is often replaced when the app runs.
fn shown_strings(ext: &str, text: &str) -> Vec<(u32, String)> {
    if ext == "strings" {
        // `"key" = "value";`, where the key may have no quotes.
        let source = Source::parse(text, Lang::ObjC);
        return source
            .strings
            .iter()
            .filter(|s| source.before(s).ends_with('='))
            .map(|s| (source.line(s.start), s.text.clone()))
            .collect();
    }
    // A string catalog: `"value" : "..."`, one to a line.
    text.lines()
        .zip(1..)
        .filter_map(|(line, number)| {
            let (_, rest) = line.split_once("\"value\"")?;
            let (_, value) = rest.split_once('"')?;
            Some((
                number,
                value.trim_end_matches(',').trim_end_matches('"').to_owned(),
            ))
        })
        .collect()
}
