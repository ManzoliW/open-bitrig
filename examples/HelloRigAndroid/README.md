# HelloRigAndroid

The smallest Android app rig can build and run: one Kotlin activity
(`dev.rig.hellorig.MainActivity`) with plain Android views, no AndroidX. It
shows "Hello, rig!" and a button that counts taps, and logs
`HelloRig started` and `tapped N times` (logcat tag `HelloRig`, and stdout).

```sh
rig run examples/HelloRigAndroid --target android-emu
```

rig builds it with the project's own Gradle wrapper (`gradlew.bat
assembleDebug` on Windows, `./gradlew assembleDebug` elsewhere), installs the
APK on an emulator, launches it and streams its output.

## Requirements

- The Android SDK with platform 36, build-tools 36 and an emulator system
  image (Android Studio's SDK Manager installs them). rig finds it from
  `ANDROID_HOME`, else the default folder (`%LOCALAPPDATA%\Android\Sdk`,
  `~/Library/Android/sdk`, `~/Android/Sdk`). Gradle reads `sdk.dir` from
  `local.properties` when Android Studio wrote one, else `ANDROID_HOME`.
- A JDK 17 or newer for Gradle (`JAVA_HOME`, or `java` on the PATH).

rig uses your own SDK and JDK; it never ships them. The first build
downloads Gradle 9.6.1 and the Android Gradle Plugin 9.5.3 (which compiles
the Kotlin).

`planted-error.patch` turns `TextView(` on line 8 of `MainActivity.kt` into
`Txt(`, to see a compiler error come back as `MainActivity.kt:8:43`:
`git apply examples/HelloRigAndroid/planted-error.patch`, and
`git apply -R` to undo it.
