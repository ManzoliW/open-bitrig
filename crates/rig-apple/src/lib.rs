//! Wrappers around the user's own Xcode tools: `xcodebuild`, `xcrun simctl`
//! and `xcresulttool`. Only built on macOS; on other systems this crate is empty.
//! Implemented from M5 on (see docs/PRD.md » Build plan).

#![cfg(target_os = "macos")]
