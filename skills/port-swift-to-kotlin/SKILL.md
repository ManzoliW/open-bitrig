---
name: port-swift-to-kotlin
description: Ports an iOS app from Swift and SwiftUI to Kotlin and Jetpack Compose, one screen at a time, running both apps with rig to compare them. Use when asked to port, convert or translate an iOS or SwiftUI app or screen to Android, Kotlin or Compose, or to choose between a port, Skip and Kotlin Multiplatform.
---

# Port a SwiftUI app to Jetpack Compose

Port behaviour, not lines. The iOS app is the specification; the result
should feel like an Android app. Finish one screen, running and compared,
before you start the next.

## 1. Is a port the right choice?

Say so before you start if another way fits better:

| Situation | Better choice |
| --- | --- |
| One team, mostly Swift, wants both apps from one SwiftUI code base, above all for a new app | [Skip](https://github.com/skiptools/skip): it compiles Swift for Android (Fuse) or turns it into Kotlin (Lite), with SwiftUI shown through Compose. It needs a Mac, and its own docs advise against converting an existing Xcode project in place: start a Skip app and move code in |
| The hard part is logic that must stay the same on both (sync, rules, parsing), and the team is fine with Kotlin | [Kotlin Multiplatform](https://kotlinlang.org/docs/multiplatform/): shared Kotlin logic, with SwiftUI and Compose on top |
| An existing app, platform-specific screens, or separate teams | A port: two native code bases, and the cost of keeping both in step |

## 2. Set up

1. Read the iOS project: its screens, navigation, model types, storage,
   network calls, permissions and packages. List the screens in order of
   dependency, starting with one that is small but real.
2. No Android project yet? `rig new "My App" --template android --id com.you.app android`
   makes one that rig can run. It has plain views: add Compose as
   [its setup page](https://developer.android.com/develop/ui/compose/setup-compose-dependencies-and-compiler)
   says for the project's Android Gradle Plugin.
3. Before changing anything, check that both run:
   `run {"path": "ios", "target": "ios-sim"}` and
   `run {"path": "android", "target": "android-emu"}`. An iOS build needs a
   paired Mac, an Android one the SDK here. If one can't run, go on, but say
   that this side was not compared.

## 3. For each screen

1. **Record the original.** Run the iOS app, go to the screen, then
   `snapshot {"simulator": "iPhone 17"}` and
   `screenshot {"simulator": "iPhone 17"}` (your device's name). Do this for
   its empty, loading, error and full states where you can reach them. Write
   down what each control does.
2. **Port from the bottom up:** model types, then storage and network, then
   the ViewModel, then the composables. Port the unit tests along with the
   logic; add some where there were none.
3. **Run it:** `run {"path": "android", "target": "android-emu"}`. Compiler
   errors come back as `path:line:col`; fix them and run again.
4. **Compare:** `screenshot {"simulator": "emulator-5554"}`, the same states,
   side by side. Check the content, order, wording, enabled controls and what
   each does, not the pixels. Then the keyboard, the Back gesture, rotation,
   dark theme and a large font. `logs {"lines": 200}` shows logcat.
5. **Drive it** with `tap`, `fill` and `wait` as on iOS. If your rig version
   refuses these on Android, use `adb shell input` or ask the user to try it.
6. Commit the screen, with what differs on purpose, then go on.

Name the device in every `snapshot`, `screenshot` and `tap` call while both
apps run: the default is the newest run's. `simulators` lists the names. When
one starts and the other stops (both on the same machine), record the original
first.

## Mapping

| SwiftUI / Swift | Compose / Kotlin | Mind |
| --- | --- | --- |
| **State** `@State` | `remember { mutableStateOf(…) }`, or `rememberSaveable` | `remember` is lost on rotation |
| `@Binding` | `value` and `onValueChange` parameters | State goes down, events go up |
| `@Observable`, `ObservableObject` | `ViewModel` with a `StateFlow`, read by `collectAsStateWithLifecycle()` | A `ViewModel` outlives rotation, not process death: `SavedStateHandle` |
| `@Environment` | Parameters or injection; `CompositionLocal` for theme-like values | |
| Value-type `struct` | `data class` with `val`s, changed by `copy()` | Classes are shared, not copied |
| `enum` with associated values | `sealed interface` | |
| **Layout** `VStack`, `HStack`, `ZStack` | `Column`, `Row`, `Box` | |
| `Spacer()` | `Spacer(Modifier.weight(1f))` | |
| `.frame(maxWidth: .infinity)` | `Modifier.fillMaxWidth()` | Modifier order matters in both |
| **Navigation** `NavigationStack`, `navigationDestination` | Navigation Compose: `NavHost` with typed routes | Pass IDs, not objects; Back must work everywhere |
| `TabView` | `Scaffold` with `NavigationBar` | Keep each tab's stack |
| `.sheet`, `.alert` | `ModalBottomSheet`, `AlertDialog` | |
| **Lists** `List`, `ForEach(id:)` | `LazyColumn`, `items(list, key = { it.id })` | Without keys, row state follows the position |
| `.refreshable`, `.swipeActions` | `PullToRefreshBox`, `SwipeToDismissBox` | |
| **Async** `async`/`await` | `suspend` functions | |
| `.task`, `.task(id:)` | `LaunchedEffect(key)`; for loading data, `viewModelScope` | Both cancel with the screen |
| `Task { }` in a button | `rememberCoroutineScope()` or `viewModelScope` `.launch { }` | |
| `AsyncSequence` | `Flow` | |
| `async let`, `TaskGroup` | `coroutineScope { async { } }` | |
| `@MainActor`, `actor` | `Dispatchers.Main`; `Mutex` or one owning coroutine | Move blocking work with `withContext(Dispatchers.IO)` |
| `CancellationError` | `CancellationException` | A broad `catch` must rethrow it |
| **Persistence** `UserDefaults`, `@AppStorage` | DataStore (Preferences) | Asynchronous |
| SwiftData, Core Data | Room | Write migrations; don't copy the schema blindly |
| Keychain | A key in Android Keystore that encrypts what you store | Not a one-to-one match |
| **Networking** `URLSession`, `Codable` | Retrofit or OkHttp, or Ktor; kotlinx.serialization | Needs the `INTERNET` permission; plain HTTP is blocked by default in both |
| `CodingKeys` | `@SerialName` | Unknown keys fail unless `ignoreUnknownKeys` |
| **Other** `Localizable.xcstrings` | `res/values/strings.xml`, `<plurals>` | `%@` becomes `%s` |
| `.accessibilityLabel` | `contentDescription` | |
| `.accessibilityIdentifier` | `Modifier.testTag`, with `testTagsAsResourceId = true` on a parent | Same ids make both apps testable alike |
| `#Preview` | `@Preview` | |

Prefer what the Android project already uses to anything in this table.

## Redesign, don't translate

- **Look:** Material 3 and its components, the system Back gesture, edge to
  edge. SF Symbols are licensed for Apple platforms only: use Material Symbols.
- **Background work:** `BGTaskScheduler` becomes WorkManager, with other rules.
- **Permissions:** asked at runtime, with other groups and a "don't ask again".
- **Push, widgets, shortcuts, payments, sign-in:** APNs, WidgetKit, App Intents,
  StoreKit and Sign in with Apple have Android counterparts, but no translation.
  Agree on each with the user, and on what the server must change.
- **iCloud and CloudKit:** there is no counterpart. It needs a decision.
- **Screens:** many sizes, split screen and foldables, where iOS code may assume
  a phone.

## Report

For each screen: what was ported, what you ran and compared (with the
screenshots), what differs on purpose, and what is untested or missing.
Never call a screen done if it only compiled.
