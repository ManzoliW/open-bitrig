use std::fs;

use tempfile::TempDir;

use super::*;

/// A folder with these files.
fn folder(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        write(dir.path(), path, text.as_bytes());
    }
    dir
}

fn write(root: &Path, path: &str, bytes: &[u8]) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// The head of a square PNG, which is all the audit reads.
fn png(size: u32) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    out.extend(size.to_be_bytes());
    out.extend(size.to_be_bytes());
    out
}

/// `severity id file:line` for each finding.
fn lines(report: &AuditReport) -> Vec<String> {
    report
        .findings
        .iter()
        .map(|f| {
            let severity = format!("{:?}", f.severity).to_lowercase();
            let mut out = format!("{severity} {}", f.id);
            if let Some(file) = &f.file {
                out.push_str(&format!(" {file}"));
            }
            if let Some(line) = f.line {
                out.push_str(&format!(":{line}"));
            }
            out
        })
        .collect()
}

fn messages(report: &AuditReport, id: &str) -> Vec<String> {
    report
        .findings
        .iter()
        .filter(|f| f.id == id)
        .map(|f| f.message.clone())
        .collect()
}

/// An Xcode 16 project: one app target whose files are the folder `App`.
fn project(settings: &str) -> String {
    format!(
        r#"// !$*UTF8*$!
{{
	archiveVersion = 1;
	objects = {{
		G0 = {{ isa = PBXGroup; children = ( G1, X1 ); sourceTree = "<group>"; }};
		G1 /* App */ = {{ isa = PBXFileSystemSynchronizedRootGroup; exceptions = ( E1 ); path = App; sourceTree = "<group>"; }};
		E1 = {{ isa = PBXFileSystemSynchronizedBuildFileExceptionSet; membershipExceptions = ( Info.plist, Mac/Only.swift ); target = T1; }};
		X1 = {{ isa = PBXFileReference; path = Config.xcconfig; sourceTree = "<group>"; }};
		P1 = {{ isa = PBXProject; buildConfigurationList = L0; mainGroup = G0; projectDirPath = ""; targets = ( T1 ); }};
		T1 = {{ isa = PBXNativeTarget; buildConfigurationList = L1; buildPhases = ( ); fileSystemSynchronizedGroups = ( G1 ); name = App; productType = "com.apple.product-type.application"; }};
		L0 = {{ isa = XCConfigurationList; buildConfigurations = ( C0 ); defaultConfigurationName = Release; }};
		C0 = {{ isa = XCBuildConfiguration; buildSettings = {{ SDKROOT = iphoneos; }}; name = Release; }};
		L1 = {{ isa = XCConfigurationList; buildConfigurations = ( C1, C2 ); defaultConfigurationName = Release; }};
		C1 = {{ isa = XCBuildConfiguration; buildSettings = {{ MARKETING_VERSION = debug; }}; name = Debug; }};
		C2 = {{ isa = XCBuildConfiguration; name = Release; buildSettings = {{
{settings}
		}}; }};
	}};
	rootObject = P1;
}}
"#
    )
}

const CLEAN_SETTINGS: &str = r#"ASSETCATALOG_COMPILER_APPICON_NAME = AppIcon;
CURRENT_PROJECT_VERSION = 7;
GENERATE_INFOPLIST_FILE = YES;
INFOPLIST_KEY_ITSAppUsesNonExemptEncryption = NO;
INFOPLIST_KEY_NSCameraUsageDescription = "Take a photo of your plant.";
IPHONEOS_DEPLOYMENT_TARGET = 16.4;
MARKETING_VERSION = 1.2;
PRODUCT_BUNDLE_IDENTIFIER = "dev.acme.$(TARGET_NAME)";"#;

const ICON_JSON: &str = r#"{ "images": [
  { "idiom": "universal", "platform": "ios", "size": "1024x1024", "filename": "icon.png" },
  { "appearances": [{ "appearance": "luminosity", "value": "dark" }], "idiom": "universal", "platform": "ios", "size": "1024x1024" }
] }"#;

const PRIVACY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>NSPrivacyAccessedAPITypes</key><array><dict>
<key>NSPrivacyAccessedAPIType</key><string>NSPrivacyAccessedAPICategoryUserDefaults</string>
<key>NSPrivacyAccessedAPITypeReasons</key><array><string>CA92.1</string></array>
</dict></array></dict></plist>"#;

/// Uses protected APIs correctly, and holds every near miss.
const CLEAN_SWIFT: &str = r#"import SwiftUI
// TODO: use CNContactStore() and http://localhost
struct MainView: View {
    var body: some View {
        Text("Todo")
        Button("Take a photo") { AVCaptureDevice.requestAccess(for: .video) { _ in } }
    }
    let docs = "https://example.com/localhost"
    func save() { UserDefaults.standard.set(1, forKey: "TODO: key"); print("TODO: log") }
    #if DEBUG
    let server = "http://localhost:3000"
    #else
    let server = "https://api.acme.dev"
    #endif
}
#Preview { Text("Lorem ipsum dolor sit amet") }
"#;

fn clean_ios() -> TempDir {
    let dir = folder(&[
        ("App.xcodeproj/project.pbxproj", &project(CLEAN_SETTINGS)),
        ("App/MainView.swift", CLEAN_SWIFT),
        // Not in the iOS target, and not in the project at all.
        ("App/Mac/Only.swift", "let s = CNContactStore()\n"),
        ("Tests/A.swift", "let u = \"http://localhost\"\n"),
        ("App/PrivacyInfo.xcprivacy", PRIVACY),
        (
            "App/Assets.xcassets/AppIcon.appiconset/Contents.json",
            ICON_JSON,
        ),
    ]);
    write(
        dir.path(),
        "App/Assets.xcassets/AppIcon.appiconset/icon.png",
        &png(1024),
    );
    dir
}

/// Replaces one setting of the clean project, or removes it.
fn with_setting(dir: &TempDir, name: &str, value: Option<&str>) {
    let mut settings: Vec<String> = CLEAN_SETTINGS
        .lines()
        .filter(|l| !l.starts_with(name))
        .map(str::to_owned)
        .collect();
    settings.extend(value.map(|v| format!("{name} = {v};")));
    write(
        dir.path(),
        "App.xcodeproj/project.pbxproj",
        project(&settings.join("\n")).as_bytes(),
    );
}

#[test]
fn a_clean_ios_app_has_no_known_problems() {
    let dir = clean_ios();
    let report = audit(dir.path()).unwrap();
    assert_eq!(lines(&report), [""; 0]);
    assert_eq!(report.summary, "no known problems found");
    assert_eq!(
        headline(&report),
        "Audited App (iOS): no known problems found"
    );
}

#[test]
fn ios_settings_are_checked_one_by_one() {
    let pbx = "App.xcodeproj/project.pbxproj";
    for (name, value, id, message) in [
        (
            "MARKETING_VERSION",
            Some("\"1.0-beta\""),
            "error ios.version",
            "`1.0-beta` is not made of numbers",
        ),
        ("MARKETING_VERSION", None, "error ios.version", "is not set"),
        (
            "MARKETING_VERSION",
            Some("1.2.3.4"),
            "error ios.version",
            "1.2.3.4",
        ),
        (
            "CURRENT_PROJECT_VERSION",
            None,
            "error ios.build-number",
            "is not set",
        ),
        (
            "CURRENT_PROJECT_VERSION",
            Some("\"\""),
            "error ios.build-number",
            "is empty",
        ),
        (
            "PRODUCT_BUNDLE_IDENTIFIER",
            Some("com.example.App"),
            "warning ios.bundle-id",
            "placeholder",
        ),
        (
            "PRODUCT_BUNDLE_IDENTIFIER",
            Some("\"dev.acme.my app\""),
            "error ios.bundle-id",
            "characters",
        ),
        (
            "PRODUCT_BUNDLE_IDENTIFIER",
            None,
            "error ios.bundle-id",
            "is not set",
        ),
        (
            "PRODUCT_BUNDLE_IDENTIFIER",
            Some("\"$(APP_ID)\""),
            "info ios.unverified",
            "$(APP_ID)",
        ),
        (
            "IPHONEOS_DEPLOYMENT_TARGET",
            Some("12.0"),
            "error ios.deployment-target",
            "iOS 13 or later",
        ),
        (
            "IPHONEOS_DEPLOYMENT_TARGET",
            Some("14.0"),
            "warning ios.deployment-target",
            "April 2027",
        ),
        (
            "IPHONEOS_DEPLOYMENT_TARGET",
            None,
            "info ios.unverified",
            "default of the Xcode",
        ),
        (
            "ASSETCATALOG_COMPILER_APPICON_NAME",
            None,
            "error ios.icon",
            "does not name",
        ),
        (
            "ASSETCATALOG_COMPILER_APPICON_NAME",
            Some("Other"),
            "error ios.icon",
            "`Other` is not in",
        ),
        (
            "INFOPLIST_KEY_ITSAppUsesNonExemptEncryption",
            None,
            "warning ios.export-compliance",
            "encryption",
        ),
    ] {
        let dir = clean_ios();
        with_setting(&dir, name, value);
        let report = audit(dir.path()).unwrap();
        let found = lines(&report);
        assert_eq!(found.len(), 1, "{name} {value:?}: {found:?}");
        assert!(found[0].starts_with(&format!("{id} {pbx}")), "{found:?}");
        let f = &report.findings[0];
        assert!(f.message.contains(message), "{}", f.message);
        assert!(!f.fix.is_empty());
        // A value that is there is pointed at.
        if value.is_some() && f.severity != AuditSeverity::Info {
            assert!(f.line.is_some(), "{name} {value:?}");
        }
    }
}

#[test]
fn an_xcconfig_makes_a_missing_value_unverified_not_missing() {
    let dir = clean_ios();
    with_setting(&dir, "MARKETING_VERSION", None);
    let file = dir.path().join("App.xcodeproj/project.pbxproj");
    let text = fs::read_to_string(&file)
        .unwrap()
        .replace("C2 = { isa", "C2 = { baseConfigurationReference = X1; isa");
    fs::write(&file, text).unwrap();
    write(dir.path(), "Config.xcconfig", b"MARKETING_VERSION = 3.0\n");
    let report = audit(dir.path()).unwrap();
    assert_eq!(report.errors, 0, "{:?}", lines(&report));
    assert_eq!(
        messages(&report, "ios.unverified"),
        ["the marketing version could not be verified: it may come from Config.xcconfig"]
    );
    assert_eq!(report.summary, "no known problems found, 1 note");
    // One that does not mention it changes nothing.
    write(dir.path(), "Config.xcconfig", b"OTHER = 3.0\n");
    let report = audit(dir.path()).unwrap();
    assert_eq!(messages(&report, "ios.version").len(), 1);
}

#[test]
fn a_flutter_app_is_checked_before_its_first_build() {
    let dir = clean_ios();
    with_setting(
        &dir,
        "CURRENT_PROJECT_VERSION",
        Some("\"$(FLUTTER_BUILD_NUMBER)\""),
    );
    let file = dir.path().join("App.xcodeproj/project.pbxproj");
    let text = fs::read_to_string(&file)
        .unwrap()
        .replace("C2 = { isa", "C2 = { baseConfigurationReference = X1; isa");
    fs::write(&file, text).unwrap();
    let flutter = "#include? \"Pods/Target Support Files/Pods-Runner/Pods-Runner.release.xcconfig\"\n#include \"Generated.xcconfig\"\n";
    write(dir.path(), "Config.xcconfig", flutter.as_bytes());
    let report = audit(dir.path()).unwrap();
    assert_eq!(
        messages(&report, "ios.unverified"),
        ["the build number could not be verified: it is set to `$(FLUTTER_BUILD_NUMBER)`"]
    );
    assert_eq!(report.findings.len(), 1);

    // Included files are read. One that is not there may set anything, but
    // the app is still known to be for iOS.
    write(
        dir.path(),
        "Config.xcconfig",
        b"#include \"b/B.xcconfig\"\n",
    );
    let circle = b"#include \"../Config.xcconfig\"\nOTHER = 1\n";
    write(dir.path(), "b/B.xcconfig", circle);
    with_setting(&dir, "MARKETING_VERSION", None);
    let text = fs::read_to_string(&file)
        .unwrap()
        .replace("C2 = { isa", "C2 = { baseConfigurationReference = X1; isa");
    fs::write(&file, text).unwrap();
    let report = audit(dir.path()).unwrap();
    assert_eq!(messages(&report, "ios.version").len(), 1);
    fs::remove_file(dir.path().join("b/B.xcconfig")).unwrap();
    let report = audit(dir.path()).unwrap();
    assert_eq!(report.apps.len(), 1);
    assert_eq!(report.errors, 0, "{:?}", lines(&report));
}

#[test]
fn planted_ios_source_problems_are_found_where_they_are() {
    let dir = clean_ios();
    let root = dir.path();
    with_setting(&dir, "INFOPLIST_KEY_NSCameraUsageDescription", Some("\"\""));
    write(
        root,
        "App/Model.swift",
        b"let store = CNContactStore()\nlet mic = AVAudioRecorder(\n)\nATTrackingManager\n    .requestTrackingAuthorization { _ in }\nlet up = ProcessInfo.processInfo.systemUptime\nlet url = URL(string: \"http://192.168.1.20:8080/api\")!\nlet t = Text(\"TODO: title\")\n",
    );
    write(
        root,
        "App/en.lproj/Localizable.strings",
        b"/* c */\n\"a\" = \"Fine\";\n\"b\" = \"Lorem ipsum dolor\";\n",
    );
    write(
        root,
        "App/Assets.xcassets/AppIcon.appiconset/icon.png",
        &png(512),
    );
    write(
        root,
        "App/Shown.xcstrings",
        b"{\n  \"lorem ipsum\" : {\n    \"value\" : \"Lorem ipsum\"\n  }\n}\n",
    );
    let report = audit(root).unwrap();
    assert_eq!(
        lines(&report),
        [
            "error ios.usage-description App.xcodeproj/project.pbxproj:23",
            "error ios.icon App/Assets.xcassets/AppIcon.appiconset/Contents.json",
            "error ios.usage-description App/Model.swift:1",
            "error ios.usage-description App/Model.swift:2",
            "error ios.usage-description App/Model.swift:4",
            "error ios.privacy-manifest App/Model.swift:6",
            "warning ios.local-url App/Model.swift:7",
            "warning ios.placeholder-text App/Model.swift:8",
            "warning ios.placeholder-text App/Shown.xcstrings:3",
            "warning ios.placeholder-text App/en.lproj/Localizable.strings:3",
        ]
    );
    assert_eq!(report.summary, "6 errors, 4 warnings");
    assert!(messages(&report, "ios.icon")[0].contains("icon.png is 512x512"));

    fs::remove_file(root.join("App/PrivacyInfo.xcprivacy")).unwrap();
    let report = audit(root).unwrap();
    let manifest = messages(&report, "ios.privacy-manifest");
    assert_eq!(manifest.len(), 1);
    assert!(
        manifest[0].contains("UserDefaults, SystemBootTime"),
        "{manifest:?}"
    );
}

#[test]
fn a_project_with_its_own_info_plist_and_entitlements() {
    let dir = clean_ios();
    write(
        dir.path(),
        "App.xcodeproj/project.pbxproj",
        project(
            r#"ASSETCATALOG_COMPILER_APPICON_NAME = AppIcon;
CODE_SIGN_ENTITLEMENTS = App/App.entitlements;
CURRENT_PROJECT_VERSION = 7;
INFOPLIST_FILE = "$(SRCROOT)/App/Info.plist";
IPHONEOS_DEPLOYMENT_TARGET = 16.0;
PRODUCT_BUNDLE_IDENTIFIER = dev.acme.app;"#,
        )
        .as_bytes(),
    );
    write(
        dir.path(),
        "App/Info.plist",
        br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
	<key>CFBundleShortVersionString</key>
	<string>$(MARKETING_VERSION)</string>
	<key>CFBundleVersion</key>
	<string>$(CURRENT_PROJECT_VERSION)</string>
	<key>NSCameraUsageDescription</key>
	<string>TODO: say why</string>
	<key>ITSAppUsesNonExemptEncryption</key>
	<false/>
	<key>NSAppTransportSecurity</key>
	<dict>
		<key>NSAllowsArbitraryLoads</key>
		<true/>
	</dict>
</dict>
</plist>
"#,
    );
    write(
        dir.path(),
        "App/App.entitlements",
        b"<plist version=\"1.0\">\n<dict>\n<key>get-task-allow</key>\n<true/>\n</dict></plist>",
    );
    let report = audit(dir.path()).unwrap();
    assert_eq!(
        lines(&report),
        [
            "error ios.get-task-allow App/App.entitlements:3",
            "error ios.version App/Info.plist",
            "error ios.usage-description App/Info.plist:8",
            "warning ios.arbitrary-loads App/Info.plist:14",
        ]
    );
    // A binary or missing Info.plist is not evidence of anything missing.
    write(dir.path(), "App/Info.plist", b"bplist00\0");
    let report = audit(dir.path()).unwrap();
    assert!(
        report
            .findings
            .iter()
            .all(|f| f.id == "ios.unverified" || f.id == "ios.get-task-allow"),
        "{:?}",
        lines(&report)
    );
    assert_eq!(messages(&report, "ios.unverified").len(), 3);
}

#[test]
fn a_project_with_build_phases() {
    let text = r#"{ objects = {
G0 = { isa = PBXGroup; children = ( G1 ); sourceTree = "<group>"; };
G1 = { isa = PBXGroup; children = ( F1, F2, F3 ); path = Sources; sourceTree = "<group>"; };
F1 = { isa = PBXFileReference; path = A.swift; sourceTree = "<group>"; };
F2 = { isa = PBXFileReference; path = Unused.swift; sourceTree = "<group>"; };
F3 = { isa = PBXFileReference; path = Shared/B.swift; sourceTree = SOURCE_ROOT; };
B1 = { isa = PBXBuildFile; fileRef = F1; };
B3 = { isa = PBXBuildFile; fileRef = F3; };
S1 = { isa = PBXSourcesBuildPhase; files = ( B1, B3 ); };
P1 = { isa = PBXProject; mainGroup = G0; targets = ( T1, T2 ); };
T1 = { isa = PBXNativeTarget; buildConfigurationList = L1; buildPhases = ( S1 ); name = Phone; productType = "com.apple.product-type.application"; };
T2 = { isa = PBXNativeTarget; buildConfigurationList = L2; buildPhases = ( ); name = Mac; productType = "com.apple.product-type.application"; };
L1 = { buildConfigurations = ( C1 ); };
L2 = { buildConfigurations = ( C2 ); };
C1 = { name = Release; buildSettings = { SDKROOT = iphoneos; }; };
C2 = { name = Release; buildSettings = { SDKROOT = macosx; }; };
}; rootObject = P1; }"#;
    let url = "let u = \"http://localhost\"\n";
    let dir = folder(&[
        ("ios/App.xcodeproj/project.pbxproj", text),
        ("ios/Sources/A.swift", url),
        ("ios/Sources/Unused.swift", url),
        ("ios/Shared/B.swift", url),
    ]);
    let report = audit(dir.path()).unwrap();
    assert_eq!(report.apps.len(), 1);
    assert_eq!(report.apps[0].name, "Phone");
    let urls: Vec<_> = lines(&report)
        .into_iter()
        .filter(|l| l.contains("local-url"))
        .collect();
    assert_eq!(
        urls,
        [
            "warning ios.local-url ios/Shared/B.swift:1",
            "warning ios.local-url ios/Sources/A.swift:1",
        ]
    );
}

const CLEAN_GRADLE: &str = r#"plugins {
    id("com.android.application")
}
android {
    namespace = "dev.acme.app"
    defaultConfig {
        applicationId = "dev.acme.app"
        minSdk = 24
        targetSdk = 36
        versionCode = 3
        versionName = "1.0"
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            signingConfig = signingConfigs.getByName("upload")
        }
    }
}
"#;

const CLEAN_MANIFEST: &str = r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android">
    <uses-permission android:name="android.permission.INTERNET" />
    <uses-permission android:name="android.permission.READ_MEDIA_IMAGES" android:maxSdkVersion="32" />
    <application android:icon="@mipmap/ic_launcher">
        <activity android:name=".MainActivity" android:exported="true">
            <intent-filter><action android:name="android.intent.action.MAIN" /></intent-filter>
        </activity>
        <receiver android:name=".Boot" android:exported="true">
            <intent-filter><action android:name="android.intent.action.BOOT_COMPLETED" /></intent-filter>
        </receiver>
        <service android:name=".Tile" android:exported="true" android:permission="android.permission.BIND_QUICK_SETTINGS_TILE" />
    </application>
</manifest>
"#;

fn clean_android() -> TempDir {
    let main = "app/src/main";
    folder(&[
        ("settings.gradle.kts", "include(\":app\")\n"),
        (
            "build.gradle.kts",
            "plugins {\n    id(\"com.android.application\") version \"9.0\" apply false\n}\n",
        ),
        ("app/build.gradle.kts", CLEAN_GRADLE),
        (&format!("{main}/AndroidManifest.xml"), CLEAN_MANIFEST),
        (&format!("{main}/res/mipmap-hdpi/ic_launcher.webp"), "x"),
        (
            &format!("{main}/java/dev/acme/Main.kt"),
            "val a = if (BuildConfig.DEBUG) \"http://10.0.2.2\" else \"https://acme.dev\"\n",
        ),
        (
            "app/src/debug/java/dev/acme/Local.kt",
            "val a = \"http://10.0.2.2\"\n",
        ),
    ])
}

#[test]
fn a_clean_android_app_has_no_known_problems() {
    let dir = clean_android();
    let report = audit(dir.path()).unwrap();
    assert_eq!(lines(&report), [""; 0]);
    assert_eq!(
        headline(&report),
        "Audited app (Android): no known problems found"
    );
}

#[test]
fn android_settings_are_checked_one_by_one() {
    for (from, to, id, line) in [
        (
            "applicationId = \"dev.acme.app\"",
            "applicationId = \"com.example.app\"",
            "error android.application-id",
            Some(7),
        ),
        (
            "applicationId = \"dev.acme.app\"",
            "applicationId = \"app\"",
            "error android.application-id",
            Some(7),
        ),
        (
            "applicationId = \"dev.acme.app\"",
            "applicationId = appId",
            "info android.unverified",
            Some(7),
        ),
        (
            "versionCode = 3",
            "versionCode = 2100000001",
            "error android.version-code",
            Some(10),
        ),
        ("versionCode = 3", "", "error android.version-code", None),
        (
            "versionCode = 3",
            "versionCode = flutter.versionCode",
            "info android.unverified",
            Some(10),
        ),
        (
            "versionName = \"1.0\"",
            "",
            "warning android.version-name",
            None,
        ),
        (
            "targetSdk = 36",
            "targetSdk = 34",
            "error android.target-sdk",
            Some(9),
        ),
        (
            "targetSdk = 36",
            "targetSdk { version = release(35) }",
            "error android.target-sdk",
            Some(9),
        ),
        (
            "targetSdk = 36",
            "targetSdk = libs.versions.target.get().toInt()",
            "info android.unverified",
            Some(9),
        ),
        ("targetSdk = 36", "", "warning android.target-sdk", None),
        ("minSdk = 24", "", "warning android.min-sdk", None),
        (
            "minSdk = 24",
            "minSdk = 37",
            "error android.min-sdk",
            Some(8),
        ),
        ("isMinifyEnabled = true", "", "info android.minify", None),
        (
            "isMinifyEnabled = true",
            "isMinifyEnabled = true; isDebuggable = true",
            "error android.debuggable",
            Some(15),
        ),
        (
            "getByName(\"upload\")",
            "getByName(\"debug\")",
            "info android.signing",
            Some(16),
        ),
        (
            "signingConfig = signingConfigs.getByName(\"upload\")",
            "",
            "info android.signing",
            None,
        ),
    ] {
        let dir = clean_android();
        assert!(CLEAN_GRADLE.contains(from));
        write(
            dir.path(),
            "app/build.gradle.kts",
            CLEAN_GRADLE.replace(from, to).as_bytes(),
        );
        let line = line.map_or(String::new(), |l| format!(":{l}"));
        assert_eq!(
            lines(&audit(dir.path()).unwrap()),
            [format!("{id} app/build.gradle.kts{line}")],
            "{to}"
        );
    }
}

#[test]
fn values_android_plugins_may_set_are_unverified() {
    let dir = clean_android();
    write(
        dir.path(),
        "app/build.gradle.kts",
        b"plugins {\n    alias(libs.plugins.acme.android.application)\n}\nandroid { namespace = \"com.example.app\" }\n",
    );
    let report = audit(dir.path()).unwrap();
    assert_eq!(
        (report.errors, report.warnings),
        (0, 0),
        "{:?}",
        lines(&report)
    );
    assert_eq!(messages(&report, "android.unverified").len(), 5);
}

#[test]
fn a_plugin_of_the_project_can_make_the_app() {
    let dir = clean_android();
    write(
        dir.path(),
        "app/build.gradle.kts",
        b"plugins { id(Plugins.App.android) }\nandroid { defaultConfig { applicationId = \"com.example.app\" } }\n",
    );
    let report = audit(dir.path()).unwrap();
    assert_eq!(report.errors, 1, "{:?}", lines(&report));
    assert_eq!(messages(&report, "android.unverified").len(), 4);

    // The same with a catalog that has the plain plugin, and with a plugin
    // from an included build next to the plain one.
    let catalog = b"[plugins]\na = { id = \"com.android.application\", version = \"9.0\" }\n";
    write(dir.path(), "gradle/libs.versions.toml", catalog);
    let report = audit(dir.path()).unwrap();
    assert_eq!(messages(&report, "android.unverified").len(), 4);
    let dir = clean_android();
    write(
        dir.path(),
        "app/build.gradle.kts",
        CLEAN_GRADLE.replace("minSdk = 24", "").as_bytes(),
    );
    let settings = b"pluginManagement { includeBuild(\"build-plugin\") }\n";
    write(dir.path(), "settings.gradle.kts", settings);
    let report = audit(dir.path()).unwrap();
    assert_eq!(
        lines(&report),
        ["info android.unverified app/build.gradle.kts"]
    );
}

#[test]
fn groovy_and_flavors() {
    let dir = clean_android();
    fs::remove_file(dir.path().join("app/build.gradle.kts")).unwrap();
    write(
        dir.path(),
        "app/build.gradle",
        br#"apply plugin: 'com.android.application'
android {
    defaultConfig {
        minSdkVersion 21
        targetSdkVersion 36
        versionName "2.0"
    }
    productFlavors {
        free { applicationId 'com.example.free'; versionCode 1 }
        paid { applicationId "dev.acme.paid"; versionCode 2 }
    }
    buildTypes { release { minifyEnabled true; signingConfig signingConfigs.release } }
}
"#,
    );
    assert_eq!(
        lines(&audit(dir.path()).unwrap()),
        [
            "error android.application-id app/build.gradle:9",
            "info android.unverified app/build.gradle",
        ]
    );
}

#[test]
fn planted_android_manifest_and_text_problems() {
    let dir = clean_android();
    let root = dir.path();
    write(root, "app/src/main/AndroidManifest.xml", br#"<manifest xmlns:android="http://schemas.android.com/apk/res/android">
    <uses-permission android:name="android.permission.READ_SMS" />
    <uses-permission android:name="android.permission.CAMERA" />
    <application
        android:debuggable="true"
        android:usesCleartextTraffic="true">
        <activity android:name=".Share">
            <intent-filter><action android:name="android.intent.action.SEND" /></intent-filter>
        </activity>
        <service android:name=".Sync" android:exported="true" />
        <provider android:name=".Files" android:exported="true" android:permission="dev.acme.FILES" />
    </application>
</manifest>
"#);
    write(root, "app/src/main/res/values/strings.xml", b"<resources>\n  <string name=\"a\">Lorem ipsum</string>\n  <string name=\"todo\">Todo</string>\n</resources>\n");
    write(
        root,
        "app/src/main/java/dev/acme/Api.java",
        b"class Api {\n  String u = \"http://10.0.2.2:3000\";\n}\n",
    );
    let manifest = "app/src/main/AndroidManifest.xml";
    assert_eq!(
        lines(&audit(root).unwrap()),
        [
            format!("error android.debuggable {manifest}:5"),
            format!("error android.exported {manifest}:7"),
            format!("warning android.restricted-permission {manifest}:2"),
            format!("warning android.icon {manifest}:4"),
            format!("warning android.cleartext-traffic {manifest}:6"),
            format!("warning android.exported {manifest}:10"),
            "warning android.local-url app/src/main/java/dev/acme/Api.java:2".to_owned(),
            "warning android.placeholder-text app/src/main/res/values/strings.xml:2".to_owned(),
            format!("info android.personal-data {manifest}:3"),
        ]
    );
}

#[test]
fn the_examples() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let ios = audit(&examples.join("HelloRig")).unwrap();
    let project = "HelloRig.xcodeproj/project.pbxproj";
    assert_eq!(
        lines(&ios),
        [
            format!("error ios.icon {project}"),
            format!("warning ios.export-compliance {project}"),
        ]
    );
    let android = audit(&examples.join("HelloRigAndroid")).unwrap();
    assert_eq!(
        lines(&android),
        [
            "warning android.icon app/src/main/AndroidManifest.xml:4",
            "info android.minify app/build.gradle.kts",
            "info android.signing app/build.gradle.kts",
        ]
    );
    // Several projects at once: findings say which app they are about.
    let all = audit(&examples).unwrap();
    assert_eq!(all.apps.len(), 3);
    assert!(
        all.findings
            .iter()
            .any(|f| f.message.starts_with("HelloRigDuo: "))
    );
}

#[test]
fn a_project_rig_cannot_check_is_not_called_clean() {
    let broken = "<<<<<<< HEAD\n";
    let dir = folder(&[("App.xcodeproj/project.pbxproj", broken)]);
    let error = audit(dir.path()).unwrap_err().to_string();
    assert!(error.starts_with("nothing could be checked"), "{error}");
    assert!(
        error.contains("App.xcodeproj/project.pbxproj: the project"),
        "{error}"
    );

    // Next to apps that were checked, it is not taken for one of them.
    let dir = clean_android();
    for app in ["a", "b"] {
        write(
            dir.path(),
            &format!("{app}/build.gradle.kts"),
            CLEAN_GRADLE.as_bytes(),
        );
    }
    write(
        dir.path(),
        "z/App.xcodeproj/project.pbxproj",
        broken.as_bytes(),
    );
    let report = audit(dir.path()).unwrap();
    assert_eq!(report.apps.len(), 3);
    assert_eq!(
        messages(&report, "ios.unverified"),
        ["the project could not be verified: rig cannot read it"]
    );
}

#[test]
fn values_set_outside_the_android_block_are_unverified() {
    let dir = clean_android();
    let script = CLEAN_GRADLE.replace("versionCode = 3", "")
        + "androidComponents { onVariants { v -> v.outputs.forEach { it.versionCode.set(3) } } }\n";
    write(dir.path(), "app/build.gradle.kts", script.as_bytes());
    assert_eq!(
        lines(&audit(dir.path()).unwrap()),
        ["info android.unverified app/build.gradle.kts"]
    );
}

#[test]
fn build_variables_that_multiply_are_not_filled_in() {
    let dir = clean_ios();
    let mut value = "\"$(V0)\";\n".to_owned();
    for i in 0..8 {
        let next = format!("$(V{})", i + 1).repeat(200);
        value.push_str(&format!("V{i} = \"{next}\";\n"));
    }
    value.push_str("V8 = \"\"");
    with_setting(&dir, "MARKETING_VERSION", Some(&value));
    assert_eq!(
        messages(&audit(dir.path()).unwrap(), "ios.unverified").len(),
        1
    );
}

#[test]
fn an_empty_description_matters_less_when_nothing_asks() {
    let dir = clean_ios();
    write(dir.path(), "App/MainView.swift", b"import SwiftUI\n");
    with_setting(&dir, "INFOPLIST_KEY_NSCameraUsageDescription", Some("\"\""));
    assert_eq!(
        lines(&audit(dir.path()).unwrap()),
        ["warning ios.usage-description App.xcodeproj/project.pbxproj:23"]
    );
}

#[test]
fn strings_files_may_leave_out_the_quotes_of_keys() {
    let dir = clean_ios();
    write(
        dir.path(),
        "App/en.lproj/InfoPlist.strings",
        b"CFBundleName = \"App\";\nCFBundleDisplayName = \"Lorem ipsum\";\n\"TODO: key\" = \"Fine\";\n",
    );
    assert_eq!(
        lines(&audit(dir.path()).unwrap()),
        ["warning ios.placeholder-text App/en.lproj/InfoPlist.strings:2"]
    );
}

/// `/dev/zero` has no end, and a size of 0.
#[cfg(unix)]
#[test]
fn links_to_devices_are_not_read() {
    let dir = clean_android();
    let manifest = dir.path().join("app/src/main/AndroidManifest.xml");
    fs::remove_file(&manifest).unwrap();
    std::os::unix::fs::symlink("/dev/zero", &manifest).unwrap();
    let report = audit(dir.path()).unwrap();
    assert!(
        messages(&report, "android.unverified")[0].starts_with("the manifest could not"),
        "{:?}",
        lines(&report)
    );
}

#[test]
fn files_on_other_drives_and_shares_are_not_read() {
    let base = std::env::temp_dir();
    assert_eq!(
        named_file(&base, "a/../b"),
        Some(normalize(&base).join("b"))
    );
    if cfg!(windows) {
        for path in [r"\\server\share\a.swift", "//server/share/a.swift"] {
            assert_eq!(named_file(&base, path), None, "{path}");
        }
    }
}

#[test]
fn folders_without_an_app_are_refused() {
    let dir = folder(&[
        ("README.md", "hi"),
        ("lib/build.gradle", "plugins { id 'com.android.library' }\n"),
        // A dependency's project is not this one's.
        ("node_modules/x/x.xcodeproj/project.pbxproj", "{}"),
    ]);
    let error = audit(dir.path()).unwrap_err().to_string();
    assert!(error.starts_with("no Xcode project"), "{error}");
    assert!(audit(&dir.path().join("nope")).is_err());
}

#[test]
fn findings_read_like_compiler_output() {
    let root = std::env::temp_dir().join("app");
    let mut f = AuditFinding {
        id: "ios.local-url".into(),
        severity: AuditSeverity::Warning,
        message: "m".into(),
        fix: "f".into(),
        file: Some("A.swift".into()),
        path: Some(root.join("A.swift").to_string_lossy().into_owned()),
        line: Some(3),
    };
    assert_eq!(
        format_finding(&f, Some(&root)),
        "A.swift:3: warning: m [ios.local-url]\n  fix: f"
    );
    f.path = None;
    assert_eq!(
        format_finding(&f, None),
        "warning: m [ios.local-url]\n  fix: f"
    );
}
