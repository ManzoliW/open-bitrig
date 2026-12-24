//! Android checks: the app modules of a Gradle project.

use std::path::{Path, PathBuf};

use super::gradle::{self, Assigned, Block};
use super::ios::{report_local_url, report_placeholder};
use super::source::{Lang, Source, is_placeholder, local_url, read_text, shorten};
use super::xml::{self, Element};
use super::{Findings, PLATFORM_ANDROID, files_under, is_placeholder_id};

/// Google Play's target API level for new apps and updates, since
/// 31 August 2026.
const TARGET_SDK: u32 = 36;
/// The same for Wear OS and Android Automotive OS.
const TARGET_SDK_WEAR_CAR: u32 = 35;
/// The same for Android TV and Android XR.
const TARGET_SDK_TV_XR: u32 = 34;
/// The largest `versionCode` Google Play takes.
const MAX_VERSION_CODE: u64 = 2_100_000_000;

/// Permissions Google Play lets only some apps have, or asks a declaration
/// for.
const RESTRICTED: [&str; 17] = [
    "ACCESS_BACKGROUND_LOCATION",
    "MANAGE_EXTERNAL_STORAGE",
    "PROCESS_OUTGOING_CALLS",
    "QUERY_ALL_PACKAGES",
    "READ_CALL_LOG",
    "READ_MEDIA_IMAGES",
    "READ_MEDIA_VIDEO",
    "READ_SMS",
    "RECEIVE_MMS",
    "RECEIVE_SMS",
    "RECEIVE_WAP_PUSH",
    "REQUEST_INSTALL_PACKAGES",
    "SEND_SMS",
    "USE_EXACT_ALARM",
    "USE_FULL_SCREEN_INTENT",
    "WRITE_CALL_LOG",
    "WRITE_SMS",
];

/// Permissions to personal data, which the Data safety form covers.
const PERSONAL: [&str; 12] = [
    "ACCESS_COARSE_LOCATION",
    "ACCESS_FINE_LOCATION",
    "ACTIVITY_RECOGNITION",
    "BODY_SENSORS",
    "CAMERA",
    "GET_ACCOUNTS",
    "READ_CALENDAR",
    "READ_CONTACTS",
    "READ_PHONE_NUMBERS",
    "READ_PHONE_STATE",
    "RECORD_AUDIO",
    "WRITE_CONTACTS",
];

/// Services other apps must be able to reach, so exported by design.
const PUBLIC_SERVICES: [&str; 3] = [
    "android.media.browse.MediaBrowserService",
    "androidx.media3.session.MediaLibraryService",
    "androidx.media3.session.MediaSessionService",
];

fn at(file: &Path, line: Option<u32>) -> Option<(&Path, Option<u32>)> {
    Some((file, line))
}

/// Checks the module of a build script; `false` if it does not build an app.
pub(super) fn audit(script: &Path, findings: &mut Findings<'_>) -> bool {
    let (Some(text), Some(dir)) = (read_text(script), script.parent()) else {
        return false;
    };
    let root = gradle::parse(&text);
    let Some(plugin) = app_plugin(&root) else {
        return false;
    };
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    findings.app(PLATFORM_ANDROID, &name);
    Module::new(script, dir, &root, plugin).check(findings);
    true
}

/// How the script applies the Android app plugin: by its id, by an alias
/// from a version catalog, which may be a plugin of the project's own, or by
/// something else, which must be one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Plugin {
    Id,
    Alias,
    Own,
}

fn app_plugin(root: &Block) -> Option<Plugin> {
    let plugins = root.named("plugins").flat_map(|b| &b.statements);
    let applied = root
        .statements
        .iter()
        .filter(|(s, _)| s.starts_with("apply"));
    let mut alias = None;
    for (statement, _) in plugins.chain(applied) {
        let statement: String = statement.split_whitespace().collect();
        if statement.contains("applyfalse") || statement.contains("apply(false)") {
            continue;
        }
        if statement.contains("\"com.android.application\"")
            || statement.contains("'com.android.application'")
        {
            return Some(Plugin::Id);
        }
        let lower = statement.to_ascii_lowercase();
        if lower.starts_with("alias(")
            && (lower.contains("android.application") || lower.contains("androidapplication"))
        {
            alias = Some(Plugin::Alias);
        }
    }
    // Only an app may set applicationId, whatever plugin makes it one.
    let has_id = || {
        root.blocks
            .iter()
            .filter(|b| b.head == "android")
            .flat_map(|b| b.named("defaultConfig"))
            .any(|b| b.assigned(&["applicationId"]) != Assigned::Missing)
    };
    alias.or_else(|| has_id().then_some(Plugin::Own))
}

struct Module<'a> {
    script: &'a Path,
    dir: &'a Path,
    /// The whole build script.
    root: &'a Block,
    /// The `android { ... }` blocks.
    android: Vec<&'a Block>,
    /// Why a value the script does not set may still be set elsewhere.
    elsewhere: Option<String>,
    /// The other build scripts a value could come from.
    other_scripts: Vec<(String, String)>,
    /// The main and release manifests that could be read.
    manifests: Vec<(PathBuf, Element)>,
}

/// A value of the app, and where it is set.
enum Known {
    Value(String, PathBuf, Option<u32>),
    Missing,
    Unknown(String, Option<u32>),
}

impl<'a> Module<'a> {
    fn new(script: &'a Path, dir: &'a Path, root: &'a Block, plugin: Plugin) -> Self {
        let gradle_root = gradle_root(dir);
        let mut elsewhere = None;
        if root.statements.iter().any(|(s, _)| {
            let s: String = s.split_whitespace().collect();
            s.starts_with("applyfrom") || s.starts_with("apply(from")
        }) {
            elsewhere = Some("the build script applies another one".to_owned());
        }
        let own_plugins = ["build-logic", "buildSrc"]
            .iter()
            .any(|d| gradle_root.join(d).is_dir())
            || ["settings.gradle", "settings.gradle.kts"]
                .iter()
                .filter_map(|f| read_text(&gradle_root.join(f)))
                .any(|t| {
                    Source::parse(&t, Lang::Gradle)
                        .code
                        .contains("includeBuild")
                });
        if plugin == Plugin::Own {
            elsewhere = Some("a Gradle plugin of this project may set it".to_owned());
        } else if plugin == Plugin::Alias || own_plugins {
            let catalog = read_text(&gradle_root.join("gradle").join("libs.versions.toml"));
            let plain = catalog.is_some_and(|t| t.contains("\"com.android.application"));
            if own_plugins || !plain {
                elsewhere = Some("a Gradle plugin of this project may set it".to_owned());
            }
        }
        let android: Vec<&Block> = root
            .blocks
            .iter()
            .filter(|b| b.head == "android" || b.head.contains("ApplicationExtension"))
            .collect();
        if android.is_empty() {
            elsewhere = Some("the build script has no android block rig can read".to_owned());
        }
        let other_scripts = dir
            .ancestors()
            .take_while(|d| d.starts_with(&gradle_root))
            .flat_map(|d| {
                ["build.gradle", "build.gradle.kts"]
                    .iter()
                    .map(|f| d.join(f))
                    .collect::<Vec<_>>()
            })
            .filter(|f| f != script)
            .filter_map(|f| {
                let text = Source::parse(&read_text(&f)?, Lang::Gradle).code;
                Some((f.file_name()?.to_string_lossy().into_owned(), text))
            })
            .collect();
        let manifests = ["main", "androidMain", "release"]
            .iter()
            .map(|set| dir.join("src").join(set).join("AndroidManifest.xml"))
            .filter_map(|path| {
                let root = xml::parse(&read_text(&path)?)?;
                Some((path, root))
            })
            .collect();
        Self {
            script,
            dir,
            root,
            android,
            elsewhere,
            other_scripts,
            manifests,
        }
    }

    /// Blocks inside `android { ... }`.
    fn blocks(&self, name: &'a str) -> impl Iterator<Item = &'a Block> {
        self.android
            .clone()
            .into_iter()
            .flat_map(move |b| b.named(name))
    }

    fn flavors(&self) -> Vec<&'a Block> {
        self.blocks("productFlavors")
            .flat_map(|b| &b.blocks)
            .collect()
    }

    fn release(&self) -> Vec<&'a Block> {
        self.blocks("buildTypes")
            .flat_map(|b| b.named("release"))
            .collect()
    }

    /// A `defaultConfig` value, or why it is not known.
    fn config(&self, names: &[&str]) -> Known {
        let mut found = Assigned::Missing;
        for block in self.blocks("defaultConfig") {
            let value = block.assigned(names);
            if value != Assigned::Missing {
                found = value;
            }
        }
        match found {
            Assigned::Literal(value, line) => {
                Known::Value(value, self.script.to_owned(), Some(line))
            }
            Assigned::Expression(e, line) => {
                Known::Unknown(format!("it is set to `{}`", shorten(&e)), Some(line))
            }
            Assigned::Missing => match self.unread(names) {
                Some(why) => Known::Unknown(why, None),
                None => Known::Missing,
            },
        }
    }

    /// Why a value that `defaultConfig` does not set may still be set.
    fn unread(&self, names: &[&str]) -> Option<String> {
        if let Some(why) = &self.elsewhere {
            return Some(why.clone());
        }
        let mentions = |text: &str| names.iter().any(|n| text.contains(n));
        // A flavor, a condition, or `androidComponents { ... }`.
        if mentioned(self.root, &|s| mentions(s)) {
            return Some("another part of the build script may set it".to_owned());
        }
        self.other_scripts
            .iter()
            .find(|(_, text)| mentions(text))
            .map(|(name, _)| format!("the parent project's {name} may set it"))
    }

    /// An attribute of the main manifest's root, such as `versionCode`.
    fn manifest_attr(&self, name: &str) -> Option<Known> {
        let (path, root) = self.manifests.first()?;
        let attr = root.attr(name)?;
        Some(if attr.value.contains('$') {
            Known::Unknown(format!("it is set to `{}`", attr.value), None)
        } else {
            Known::Value(attr.value.clone(), path.clone(), Some(attr.line))
        })
    }

    fn check(&self, findings: &mut Findings<'_>) {
        self.application_id(findings);
        self.versions(findings);
        self.sdks(findings);
        self.release_build(findings);
        if self.manifests.is_empty() {
            findings.unverified(
                PLATFORM_ANDROID,
                "the manifest",
                "there is no readable src/main/AndroidManifest.xml",
                at(self.script, None),
            );
        }
        for (path, manifest) in &self.manifests {
            self.manifest(path, manifest, findings);
        }
        self.icon(findings);
        self.permissions(findings);
        self.text(findings);
    }

    fn application_id(&self, findings: &mut Findings<'_>) {
        const FIX: &str =
            "Set applicationId to an ID under a domain you own, such as `com.acme.myapp`.";
        let flavors = self.flavors();
        let mut ids = Vec::new();
        let mut set = 0;
        for flavor in &flavors {
            match flavor.assigned(&["applicationId"]) {
                Assigned::Literal(id, line) => {
                    ids.push(Known::Value(id, self.script.to_owned(), Some(line)));
                    set += 1;
                }
                Assigned::Expression(..) => set += 1,
                Assigned::Missing => {}
            }
        }
        if set == 0 || set < flavors.len() {
            ids.push(match self.config(&["applicationId"]) {
                // Gradle falls back to the namespace, and before that to the
                // manifest's package.
                Known::Missing => {
                    let namespace = self
                        .android
                        .iter()
                        .map(|b| b.assigned(&["namespace"]))
                        .find(|v| *v != Assigned::Missing);
                    match namespace {
                        Some(Assigned::Literal(id, line)) => {
                            Known::Value(id, self.script.to_owned(), Some(line))
                        }
                        Some(Assigned::Expression(e, line)) => Known::Unknown(
                            format!("the namespace is `{}`", shorten(&e)),
                            Some(line),
                        ),
                        _ => self.manifest_attr("package").unwrap_or(Known::Missing),
                    }
                }
                known => known,
            });
        }
        for id in ids {
            match id {
                Known::Value(id, file, line) => {
                    let parts: Vec<&str> = id.split('.').collect();
                    let valid = parts.len() >= 2
                        && parts.iter().all(|p| {
                            p.starts_with(|c: char| c.is_ascii_alphabetic())
                                && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                        });
                    if !valid {
                        findings.error(
                            "android.application-id",
                            format!("the application ID `{id}` is not valid: it needs two or more parts that start with a letter and hold only letters, digits and underscores"),
                            FIX,
                            at(&file, line),
                        );
                    } else if id.starts_with("com.example.") {
                        findings.error(
                            "android.application-id",
                            format!("the application ID `{id}` is a placeholder: Google Play refuses com.example"),
                            FIX,
                            at(&file, line),
                        );
                    } else if is_placeholder_id(&id) {
                        findings.warning(
                            "android.application-id",
                            format!("the application ID `{id}` is a placeholder; it cannot change after the first upload"),
                            FIX,
                            at(&file, line),
                        );
                    }
                }
                Known::Unknown(why, line) => findings.unverified(
                    PLATFORM_ANDROID,
                    "the application ID",
                    &why,
                    at(self.script, line),
                ),
                Known::Missing => findings.error(
                    "android.application-id",
                    "the application ID is not set",
                    FIX,
                    at(self.script, None),
                ),
            }
        }
    }

    fn versions(&self, findings: &mut Findings<'_>) {
        let read = |name: &str| match self.config(&[name]) {
            Known::Missing => self
                .manifest_attr(&format!("android:{name}"))
                .unwrap_or(Known::Missing),
            known => known,
        };
        let fix = format!(
            "Set versionCode to a whole number from 1 to {MAX_VERSION_CODE}, higher for every upload."
        );
        match read("versionCode") {
            Known::Value(value, file, line) => {
                let code = value.parse::<u64>().unwrap_or(0);
                if code == 0 || code > MAX_VERSION_CODE {
                    findings.error(
                        "android.version-code",
                        format!("versionCode `{value}` is not a whole number from 1 to {MAX_VERSION_CODE}"),
                        fix,
                        at(&file, line),
                    );
                }
            }
            Known::Unknown(why, line) => {
                findings.unverified(PLATFORM_ANDROID, "versionCode", &why, at(self.script, line))
            }
            Known::Missing => findings.error(
                "android.version-code",
                "versionCode is not set",
                fix,
                at(self.script, None),
            ),
        }
        let fix = "Set versionName to the version users see, such as `1.0.0`.";
        match read("versionName") {
            Known::Value(value, file, line) if value.trim().is_empty() => findings.warning(
                "android.version-name",
                "versionName is empty",
                fix,
                at(&file, line),
            ),
            Known::Value(..) => {}
            Known::Unknown(why, line) => {
                findings.unverified(PLATFORM_ANDROID, "versionName", &why, at(self.script, line))
            }
            Known::Missing => findings.warning(
                "android.version-name",
                "versionName is not set",
                fix,
                at(self.script, None),
            ),
        }
    }

    /// The API level Google Play asks of this kind of device, and its name.
    fn required_target(&self) -> (u32, &'static str) {
        let features = || {
            self.manifests
                .iter()
                .flat_map(|(_, m)| m.all("uses-feature"))
                .filter(|f| f.value("android:required") != Some("false"))
                .filter_map(|f| f.value("android:name"))
        };
        if features().any(|f| f == "android.hardware.type.watch") {
            (TARGET_SDK_WEAR_CAR, "Wear OS apps")
        } else if features().any(|f| f == "android.hardware.type.automotive") {
            (TARGET_SDK_WEAR_CAR, "Android Automotive OS apps")
        } else if features().any(|f| f == "android.software.leanback") {
            (TARGET_SDK_TV_XR, "Android TV apps")
        } else if features().any(|f| f.starts_with("android.software.xr.")) {
            (TARGET_SDK_TV_XR, "Android XR apps")
        } else {
            (TARGET_SDK, "apps")
        }
    }

    fn target_sdk(&self) -> Known {
        self.config(&["targetSdk", "targetSdkVersion"])
    }

    fn sdks(&self, findings: &mut Findings<'_>) {
        let target = self.target_sdk();
        let min = self.config(&["minSdk", "minSdkVersion"]);
        let number = |k: &Known| match k {
            Known::Value(v, ..) => v.parse::<u32>().ok(),
            _ => None,
        };
        if let (Some(m), Some(t), Known::Value(_, file, line)) =
            (number(&min), number(&target), &min)
            && m > t
        {
            findings.error(
                "android.min-sdk",
                format!("minSdk {m} is higher than targetSdk {t}"),
                "Lower minSdk or raise targetSdk.",
                at(file, *line),
            );
        }
        let (required, apps) = self.required_target();
        let fix = format!(
            "Set targetSdk to {required} or higher and test the app on that Android version."
        );
        match &target {
            Known::Value(value, file, line) => match number(&target) {
                Some(api) if api < required => findings.error(
                    "android.target-sdk",
                    format!("the app targets API level {api}, but Google Play asks API level {required} or higher of new {apps} and updates"),
                    fix,
                    at(file, *line),
                ),
                Some(_) => {}
                // A preview codename.
                None => findings.unverified(
                    PLATFORM_ANDROID,
                    "targetSdk",
                    &format!("it is `{value}`"),
                    at(file, *line),
                ),
            },
            Known::Unknown(why, line) => {
                findings.unverified(PLATFORM_ANDROID, "targetSdk", why, at(self.script, *line));
            }
            Known::Missing => findings.warning(
                "android.target-sdk",
                "targetSdk is not set, so it depends on the Android Gradle plugin",
                fix,
                at(self.script, None),
            ),
        }
        match min {
            Known::Unknown(why, line) => {
                findings.unverified(PLATFORM_ANDROID, "minSdk", &why, at(self.script, line));
            }
            Known::Missing => findings.warning(
                "android.min-sdk",
                "minSdk is not set, so the app claims to run on every Android version",
                "Set minSdk to the oldest API level you test, such as 24.",
                at(self.script, None),
            ),
            Known::Value(..) => {}
        }
    }

    fn release_build(&self, findings: &mut Findings<'_>) {
        let release = self.release();
        let value = |names: &[&str]| {
            release
                .iter()
                .map(|b| b.assigned(names))
                .rfind(|v| *v != Assigned::Missing)
                .unwrap_or(Assigned::Missing)
        };
        if let Assigned::Literal(v, line) = value(&["isDebuggable", "debuggable"])
            && v == "true"
        {
            findings.error(
                "android.debuggable",
                "the release build is debuggable: Google Play refuses it",
                "Remove isDebuggable from the release build type.",
                at(self.script, Some(line)),
            );
        }
        // What the release build leaves unset may be set by another script.
        let known = self.elsewhere.is_none();
        let minify = ["isMinifyEnabled", "minifyEnabled"];
        let off = match value(&minify) {
            Assigned::Literal(v, line) if v == "false" => Some(Some(line)),
            Assigned::Missing if known && self.unread(&minify).is_none() => Some(None),
            _ => None,
        };
        if let Some(line) = off {
            findings.info(
                "android.minify",
                "the release build is not minified by R8, so it is larger than it could be",
                "Set isMinifyEnabled = true in the release build type and test that build.",
                at(self.script, line),
            );
        }
        match value(&["signingConfig"]) {
            Assigned::Expression(e, line)
                if ["signingConfigs.debug", "\"debug\"", "'debug'"]
                    .iter()
                    .any(|d| e.contains(d)) =>
            {
                findings.info(
                    "android.signing",
                    "the release build is signed with the debug key, which Google Play refuses",
                    "Create an upload key and a release signing config that uses it.",
                    at(self.script, Some(line)),
                );
            }
            Assigned::Missing if known && self.unread(&["signingConfig"]).is_none() => findings
                .info(
                    "android.signing",
                    "the build script does not sign the release build",
                    "Add a signingConfig to the release build type, or sign the bundle before you upload it.",
                    at(self.script, None),
                ),
            _ => {}
        }
    }

    fn manifest(&self, path: &Path, manifest: &Element, findings: &mut Findings<'_>) {
        for app in manifest.all("application") {
            if let Some(attr) = app.attr("android:debuggable").filter(|a| a.value == "true") {
                findings.error(
                    "android.debuggable",
                    "android:debuggable is true for every build: Google Play refuses it",
                    "Remove android:debuggable; Gradle sets it for debug builds.",
                    at(path, Some(attr.line)),
                );
            }
            if let Some(attr) = app
                .attr("android:usesCleartextTraffic")
                .filter(|a| a.value == "true")
            {
                findings.warning(
                    "android.cleartext-traffic",
                    "android:usesCleartextTraffic allows unencrypted HTTP to every server",
                    "Remove it and use HTTPS, or allow only the servers that need it in a network security config.",
                    at(path, Some(attr.line)),
                );
            }
            for component in &app.children {
                self.component(path, app, component, findings);
            }
        }
    }

    fn component(
        &self,
        path: &Path,
        app: &Element,
        component: &Element,
        findings: &mut Findings<'_>,
    ) {
        let kind = component.name.as_str();
        if ![
            "activity",
            "activity-alias",
            "service",
            "receiver",
            "provider",
        ]
        .contains(&kind)
            || component.value("tools:node") == Some("remove")
        {
            return;
        }
        let name = component.value("android:name").unwrap_or("?");
        let filters = component.all("intent-filter").count() > 0;
        let place = at(path, Some(component.line));
        let Some(exported) = component.value("android:exported") else {
            let old = matches!(self.target_sdk(), Known::Value(v, ..) if v.parse::<u32>().is_ok_and(|v| v < 31));
            // A library's component may get the attribute when manifests are
            // merged.
            if filters && !old && kind != "provider" && component.attr("tools:node").is_none() {
                findings.error(
                    "android.exported",
                    format!("the {kind} {name} has an intent filter but no android:exported, which Android 12 and later require"),
                    "Set android:exported to true if other apps start it, else to false.",
                    place,
                );
            }
            return;
        };
        let guarded = [component, app]
            .iter()
            .any(|e| e.attr("android:permission").is_some())
            || (component.attr("android:readPermission").is_some()
                && component.attr("android:writePermission").is_some());
        if exported != "true" || guarded {
            return;
        }
        let actions: Vec<&str> = component
            .all("intent-filter")
            .flat_map(|f| f.all("action"))
            .filter_map(|a| a.value("android:name"))
            .collect();
        let open = match kind {
            // Activities with a filter are meant to be started from outside.
            "activity" | "activity-alias" => !filters,
            // Android itself sends its broadcasts.
            "receiver" => actions.is_empty() || !actions.iter().all(|a| a.starts_with("android.")),
            "service" => !actions.iter().any(|a| PUBLIC_SERVICES.contains(a)),
            _ => true,
        };
        if open {
            findings.warning(
                "android.exported",
                format!("any app can use the {kind} {name}: it is exported without a permission"),
                "Set android:exported to false, or require a permission with android:permission.",
                place,
            );
        }
    }

    fn icon(&self, findings: &mut Findings<'_>) {
        const FIX: &str = "Add a launcher icon (Android Studio: New, Image Asset) and set android:icon=\"@mipmap/ic_launcher\" on <application>.";
        let Some((path, app)) = self
            .manifests
            .iter()
            .find_map(|(path, m)| Some((path, m.child("application")?)))
        else {
            return;
        };
        let icon = self
            .manifests
            .iter()
            .filter_map(|(path, m)| Some((path, m.child("application")?.attr("android:icon")?)))
            .next_back();
        let Some((path, icon)) = icon else {
            findings.warning(
                "android.icon",
                "the app has no launcher icon, so it shows Android's default one",
                FIX,
                at(path, Some(app.line)),
            );
            return;
        };
        let reference = icon.value.trim_start_matches('@');
        if reference.starts_with("android:") {
            findings.warning(
                "android.icon",
                format!("the launcher icon `{}` is Android's own", icon.value),
                FIX,
                at(path, Some(icon.line)),
            );
            return;
        }
        let place = at(path, Some(icon.line));
        let Some((kind, name)) = reference
            .split_once('/')
            .filter(|_| !icon.value.contains('$'))
        else {
            let why = format!("it is set to `{}`", icon.value);
            findings.unverified(PLATFORM_ANDROID, "the launcher icon", &why, place);
            return;
        };
        let found = files_under(&self.dir.join("src")).iter().any(|f| {
            // `ic_launcher.webp` in `mipmap-hdpi`; `.9.png` has two dots.
            let file = f.file_name().unwrap_or_default().to_string_lossy();
            let folder = f.parent().and_then(Path::file_name).unwrap_or_default();
            file.split('.').next() == Some(name)
                && folder.to_string_lossy().split('-').next() == Some(kind)
        });
        if !found {
            findings.unverified(
                PLATFORM_ANDROID,
                "the launcher icon",
                &format!("`{}` is not in this module's src folder, so it must come from another module or folder", icon.value),
                place,
            );
        }
    }

    fn permissions(&self, findings: &mut Findings<'_>) {
        let mut personal = Vec::new();
        let mut first = None;
        for (path, manifest) in &self.manifests {
            let uses = manifest
                .all("uses-permission")
                .chain(manifest.all("uses-permission-sdk-23"));
            for permission in uses {
                // One limited to old versions is not asked for today.
                if permission.value("tools:node") == Some("remove")
                    || permission.attr("android:maxSdkVersion").is_some()
                {
                    continue;
                }
                let Some(name) = permission
                    .value("android:name")
                    .and_then(|n| n.strip_prefix("android.permission."))
                else {
                    continue;
                };
                if RESTRICTED.contains(&name) {
                    findings.warning(
                        "android.restricted-permission",
                        format!("{name} is restricted on Google Play: only some kinds of apps may ask for it, after a declaration"),
                        "Remove it if the app works without it; else be ready to declare its use in Play Console.",
                        at(path, Some(permission.line)),
                    );
                } else if PERSONAL.contains(&name) {
                    personal.push(name);
                    first.get_or_insert((path, permission.line));
                }
            }
        }
        if let Some((path, line)) = first {
            personal.dedup();
            findings.info(
                "android.personal-data",
                format!("the app asks for personal data: {}", personal.join(", ")),
                "Ask for each when it is needed, and cover it in the Data safety form and the privacy policy.",
                at(path, Some(line)),
            );
        }
    }

    fn text(&self, findings: &mut Findings<'_>) {
        for set in ["main", "androidMain", "commonMain", "release"] {
            for path in files_under(&self.dir.join("src").join(set)) {
                if let Some(lang @ Lang::Jvm) = Lang::of(&path) {
                    let Some(text) = read_text(&path) else {
                        continue;
                    };
                    let source = Source::parse(&text, lang);
                    for (line, url) in source.local_urls() {
                        report_local_url(findings, PLATFORM_ANDROID, &path, line, &url);
                    }
                    for (line, text) in source.placeholders() {
                        report_placeholder(findings, PLATFORM_ANDROID, &path, line, &text);
                    }
                } else if is_values_file(&path) {
                    let Some(root) = read_text(&path).and_then(|t| xml::parse(&t)) else {
                        continue;
                    };
                    for string in root.all("string") {
                        if is_placeholder(&string.text) {
                            let text = shorten(&string.text);
                            report_placeholder(
                                findings,
                                PLATFORM_ANDROID,
                                &path,
                                string.line,
                                &text,
                            );
                        }
                        if let Some(url) = local_url(&string.text) {
                            report_local_url(findings, PLATFORM_ANDROID, &path, string.line, &url);
                        }
                    }
                }
            }
        }
    }
}

/// `res/values/*.xml`, also for a language or a device.
fn is_values_file(path: &Path) -> bool {
    let folder = path.parent().and_then(Path::file_name).unwrap_or_default();
    path.extension().is_some_and(|x| x == "xml")
        && folder.to_string_lossy().split('-').next() == Some("values")
}

/// The folder of the module's `settings.gradle`, else the module's own.
fn gradle_root(dir: &Path) -> PathBuf {
    dir.ancestors()
        .take(6)
        .find(|d| {
            ["settings.gradle", "settings.gradle.kts"]
                .iter()
                .any(|f| d.join(f).is_file())
        })
        .unwrap_or(dir)
        .to_owned()
}

/// Whether a statement or a head in the block, at any depth, matches.
fn mentioned(block: &Block, matches: &dyn Fn(&str) -> bool) -> bool {
    let mut todo = vec![block];
    while let Some(block) = todo.pop() {
        if matches(&block.head) || block.statements.iter().any(|(s, _)| matches(s)) {
            return true;
        }
        todo.extend(&block.blocks);
    }
    false
}
