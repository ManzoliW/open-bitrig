# 019: Project audit

`rig audit [path] [--json] [--strict]` reads an app project's files and
reports problems that commonly get it refused at upload or rejected in
review. It needs no Mac, no Xcode or Gradle, no network and no store account.
The same check is the protocol method `project.audit`, the MCP tool `audit`
and the Audit tab of the web UI's drawer. The code is `rig_core::audit`; the
CLI goes through `rigd` like everything else. A paired machine cannot call
it: it reads any folder the local user can.

The summary is "no known problems found", never that an app will be accepted.

## Findings

Each has a stable id, a severity, a message, a fix, and a file and line when
there is one. An **error** is something a store refuses, or that crashes the
app; a **warning** commonly causes a rejection or a delay, or is a rule soon;
an **info** is a fact to know. A value rig cannot read (a build variable, an
xcconfig, a version catalog, a Gradle plugin of the project's own) is
`*.unverified` (info): rig does not guess.

| Id | Severity | Reported when |
| --- | --- | --- |
| `ios.version` | error | Marketing version not set, or not one to three numbers |
| `ios.build-number` | error | Build number not set, or not numbers and dots |
| `ios.bundle-id` | error, warning | Not set or invalid; a placeholder such as `com.example` is a warning |
| `ios.deployment-target` | error, warning | Below iOS 13; below iOS 15 is a warning |
| `ios.icon` | error | No app icon set, or no 1024x1024 image in it |
| `ios.usage-description` | error, warning | Code uses a protected API and its `NS...UsageDescription` is missing, empty or a placeholder; an empty one or a placeholder that no code asks for is a warning |
| `ios.privacy-manifest` | error | Code uses a required-reason API that no `PrivacyInfo.xcprivacy` declares |
| `ios.arbitrary-loads` | warning | `NSAllowsArbitraryLoads` is on |
| `ios.export-compliance` | warning | `ITSAppUsesNonExemptEncryption` not set |
| `ios.get-task-allow` | error | The release entitlements allow debugging |
| `ios.local-url` | warning | Release code holds a localhost or private-network URL |
| `ios.placeholder-text` | warning | "Lorem ipsum", "TODO: ..." and the like where users see it |
| `ios.no-app` | info | An Xcode project without an iOS app target |
| `android.application-id` | error, warning | Not set, invalid or `com.example`; another placeholder is a warning |
| `android.version-code` | error | Not set, or not from 1 to 2100000000 |
| `android.version-name` | warning | Not set or empty |
| `android.target-sdk` | error, warning | Below Google Play's level (36; Wear OS and cars 35; TV and XR 34); not set is a warning |
| `android.min-sdk` | error, warning | Above targetSdk; not set is a warning |
| `android.debuggable` | error | The release build or the main manifest is debuggable |
| `android.cleartext-traffic` | warning | `usesCleartextTraffic` is on |
| `android.exported` | error, warning | An intent filter without `android:exported`; a service, receiver or provider open to every app is a warning |
| `android.icon` | warning | No launcher icon, or Android's own |
| `android.restricted-permission` | warning | A permission Google Play restricts |
| `android.personal-data` | info | Permissions the Data safety form must cover |
| `android.minify`, `android.signing` | info | The release build is not minified, not signed by the script, or signed with the debug key |
| `android.local-url`, `android.placeholder-text` | warning | As on iOS |

Exit codes: 0 without errors, 1 with errors (with `--strict`, also with
warnings), 2 when the audit could not run, so a script never takes a stopped
`rigd` for a clean project. The same holds when there are projects but rig
could not check any app in them, such as a project file with merge conflicts.

## Few false positives over many checks

Only release settings count, and only files of the app's own target or
module. Comments, `#if DEBUG` code, SwiftUI previews and Android debug source
sets are left out. Storyboards are not searched for placeholder text, because
their sample text is often replaced at run time. Export compliance is not
asked of App Clips, which are part of their app's build.

An xcconfig file and the files it includes are searched for a setting's name.
If one sets it, or cannot be read, the value is unverified. CocoaPods' files
and Flutter's `Generated.xcconfig` are passed over: they set only their own
variables, and are missing before the first build.

The project may not be trusted. A path in it that leads to another drive or
a network share is not opened (Windows would sign in to that server), nor is
a link to a device.

## Store rules, and where they come from

Checked in December 2026. The levels are constants in `ios.rs` and
`android.rs` and need an update when the stores move.

- iOS 13 minimum target since 9 September 2026:
  <https://developer.apple.com/news/upcoming-requirements/>
- iOS 15 minimum target from April 2027: <https://developer.apple.com/ios/submit/>
- Required-reason APIs, not accepted undeclared since 1 May 2024:
  <https://developer.apple.com/documentation/bundleresources/describing-use-of-required-reason-api>
- App icon: <https://developer.apple.com/documentation/xcode/configuring-your-app-icon>
- Export compliance:
  <https://developer.apple.com/documentation/security/complying-with-encryption-export-regulations>
- Version formats:
  <https://developer.apple.com/documentation/bundleresources/information-property-list/cfbundleshortversionstring>,
  <https://developer.apple.com/documentation/bundleresources/information-property-list/cfbundleversion>
- Google Play target levels since 31 August 2026:
  <https://developer.android.com/google/play/requirements/target-sdk>,
  <https://support.google.com/googleplay/android-developer/answer/11926878>
- `android:exported`:
  <https://developer.android.com/about/versions/12/behavior-changes-12>
- `versionCode`: <https://developer.android.com/studio/publish/versioning>
- Debuggable apps:
  <https://developer.android.com/privacy-and-security/risks/android-debuggable>
- Cleartext traffic:
  <https://developer.android.com/guide/topics/manifest/application-element>
- Restricted permissions:
  <https://support.google.com/googleplay/android-developer/answer/9888170>

Common knowledge that was not confirmed on an official page: Google Play
refusing `com.example`, debuggable and debug-signed uploads; Apple refusing
`get-task-allow`; App Review asking for a reason for
`NSAllowsArbitraryLoads`; iOS ending an app that uses a protected API without
its usage description. No finding was compared with a real upload: the
project has no store accounts.

## Not checked

- Extensions, watch apps and macOS apps; code in local Swift packages,
  frameworks and other Gradle modules.
- `@AppStorage` as a use of UserDefaults, and `stat` and `creationDate`,
  whose names are too common to tell.
- The icon's alpha channel, the SDK the app is built with, and Android's
  network security config.
- Values in xcconfig files and version catalogs: reported as unverified.
