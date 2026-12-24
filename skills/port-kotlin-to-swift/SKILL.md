---
name: port-kotlin-to-swift
description: Ports an Android app from Kotlin and Jetpack Compose to Swift and SwiftUI, one screen at a time, running both apps with rig to compare them. Use when asked to port, convert or translate an Android, Kotlin or Compose app or screen to iOS, Swift or SwiftUI, or to choose between a port, Kotlin Multiplatform and Skip.
---

# Port a Jetpack Compose app to SwiftUI

Port behaviour, not lines. The Android app is the specification; the result
should feel like an iOS app. Finish one screen, running and compared, before
you start the next.

## 1. Is a port the right choice?

Say so before you start if another way fits better:

| Situation | Better choice |
| --- | --- |
| The app is Kotlin already, and its logic (sync, rules, parsing) must stay the same on both | [Kotlin Multiplatform](https://kotlinlang.org/docs/multiplatform/): move the logic to shared code and write only the UI in SwiftUI. Its libraries must support iOS: Android-only ones need replacing |
| The same UI on both matters more than a native one | Compose Multiplatform, which also runs on iOS |
| The team wants to leave Kotlin and keep one Swift code base | [Skip](https://github.com/skiptools/skip) runs Swift and SwiftUI on Android. It doesn't convert Kotlin, so this is a rewrite that replaces the Android app too |
| Platform-specific screens, or separate teams | A port: two native code bases, and the cost of keeping both in step |

All of these build the iOS app with Xcode on a Mac.

## 2. Set up

1. Read the Android project: its screens, navigation graph, model types,
   storage, network calls, permissions and libraries. Note any screens still
   in XML views. List the screens in order of dependency, starting with one
   that is small but real.
2. No iOS project yet? `rig new "My App" --template ios --id com.you.app ios`
   makes one that rig can run (SwiftUI, iOS 17). Files added to its source
   folder join the target by themselves: don't edit `project.pbxproj` for that.
3. Before changing anything, check that both run:
   `run {"path": "android", "target": "android-emu"}` and
   `run {"path": "ios", "target": "ios-sim"}`. An iOS build needs a paired
   Mac, an Android one the SDK here. If one can't run, go on, but say that
   this side was not compared.

## 3. For each screen

1. **Record the original.** Run the Android app, go to the screen, then
   `screenshot {"simulator": "emulator-5554"}` (your device's name), and
   `snapshot {"simulator": "emulator-5554"}` if your rig version supports it on
   Android. Do this for its empty, loading, error and full states where you can
   reach them. Write down what each control does.
2. **Port from the bottom up:** model types, then storage and network, then
   the observable model, then the views. Port the unit tests along with the
   logic; add some where there were none.
3. **Compile:** `build {"path": "ios"}`. Errors come back as `path:line:col`;
   fix them and build again.
4. **Run and compare:** `run {"path": "ios", "target": "ios-sim"}`, then
   `screenshot {"simulator": "iPhone 17"}`, the same states, side by side.
   Check the content, order, wording, enabled controls and what each does, not
   the pixels. Then the keyboard, dark mode and a large text size.
   `logs {"lines": 200}` shows what the app printed.
5. **Drive it:** `snapshot {"simulator": "iPhone 17"}`, then `tap`, `fill` and
   `wait` through what the screen does.
6. Commit the screen, with what differs on purpose, then go on.

Name the device in every `snapshot`, `screenshot` and `tap` call while both
apps run: the default is the newest run's. `simulators` lists the names. When
one starts and the other stops (both on the same machine), record the original
first.

## Mapping

| Compose / Kotlin | SwiftUI / Swift | Mind |
| --- | --- | --- |
| **State** `remember { mutableStateOf(…) }` | `@State private var` | |
| `rememberSaveable` | `@State`; `@SceneStorage` to outlive the process | iOS doesn't rebuild the screen on rotation |
| `value` and `onValueChange` parameters | `@Binding` | |
| `ViewModel` with a `StateFlow` | An `@Observable @MainActor` class held in `@State` | `@Observable` needs iOS 17; before that `ObservableObject` |
| `CompositionLocal` | `@Environment` | |
| `data class`, `copy()` | `struct` with `var`s | Swift copies on assignment |
| `sealed interface` | `enum` with associated values | |
| `null`, `?.`, `?:`, `!!` | Optionals, `?.`, `??`, `!` | |
| **Layout** `Column`, `Row`, `Box` | `VStack`, `HStack`, `ZStack` | |
| `Modifier.weight(1f)` | `.frame(maxWidth: .infinity)` or `Spacer()` | No exact match for unequal weights: `Layout` or `Grid` |
| `Modifier.padding` and others | View modifiers | Order matters in both |
| **Navigation** `NavHost`, routes | `NavigationStack(path:)`, `.navigationDestination(for:)` | Routes become `Hashable` values |
| `Scaffold` with `NavigationBar` | `TabView`, one `NavigationStack` in each tab | |
| `ModalBottomSheet`, `AlertDialog` | `.sheet`, `.alert`, `.confirmationDialog` | |
| `BackHandler` | None: ask in the sheet or hide the back button | |
| **Lists** `LazyColumn`, `items(key =)` | `List`, or `ScrollView` with `LazyVStack`; `Identifiable` | Stable ids, not indexes |
| `PullToRefreshBox`, `SwipeToDismissBox` | `.refreshable`, `.swipeActions` | |
| **Async** `suspend` | `async throws` | |
| `LaunchedEffect(key)` | `.task(id:)` | Both cancel with the screen |
| `viewModelScope.launch` | `Task { }` in the model | It doesn't cancel by itself: keep it and cancel it |
| `Flow`, `StateFlow` | `AsyncStream`; for UI state, an `@Observable` property | |
| `coroutineScope { async { } }` | `async let`, `withThrowingTaskGroup` | |
| `withContext(Dispatchers.IO)` | An `actor` or other code off the main actor | Which code runs there depends on the Swift version's settings |
| **Persistence** DataStore, `SharedPreferences` | `UserDefaults`, `@AppStorage` | |
| Room | SwiftData (iOS 17), Core Data or GRDB | SQL queries become predicates, or stay SQL with GRDB |
| Android Keystore | Keychain | |
| **Networking** Retrofit, OkHttp, Ktor | `URLSession` with `async` | Interceptors become a small client type; plain HTTP is blocked by default in both |
| kotlinx.serialization, `@SerialName` | `Codable`, `CodingKeys` | A missing key fails, even with a default value, unless it is optional |
| **Other** `strings.xml`, `<plurals>` | String Catalog (`Localizable.xcstrings`) | `%s` becomes `%@` |
| `contentDescription` | `.accessibilityLabel` | |
| `Modifier.testTag` | `.accessibilityIdentifier` | Same ids make both apps testable alike |
| `@Preview` | `#Preview` | |
| Hilt, Koin | Initializers and `@Environment` | |

Prefer what the iOS project already uses to anything in this table.

## Redesign, don't translate

- **Look:** iOS navigation bars, sheets, swipe back and SF Symbols, not
  Material components. There is no system Back button: every screen needs a
  way out.
- **Background work:** WorkManager and foreground services have no equal. iOS
  decides when `BGTaskScheduler` work runs; anything promised "every 15
  minutes" needs a new design.
- **Permissions:** each needs a reason in `Info.plist`, without which the app
  crashes on asking. iOS asks once; after that, only Settings.
- **Intents, widgets, push, payments, sign-in:** universal links, WidgetKit, APNs,
  StoreKit and the App Store's rules on payments and sign-in are different
  products. Agree on each with the user, and on what the server must change.
- **What iOS doesn't allow:** reading other apps, SMS or call logs, drawing over
  other apps, open file access. It needs a decision.
- **Release:** a device or the App Store needs an Apple developer team; the
  simulator doesn't.

## Report

For each screen: what was ported, what you ran and compared (with the
screenshots), what differs on purpose, and what is untested or missing.
Never call a screen done if it only compiled.
