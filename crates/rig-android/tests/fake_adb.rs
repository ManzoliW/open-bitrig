//! `Android::Real` against a stand-in `adb` (`tests/fake-adb/adb`): a shell
//! script that joins its arguments into a line and gives that to `sh`, as a
//! device does, with `uiautomator`, `input` and the like made up there. So
//! this checks the lines rig sends, quoting included, with a real shell;
//! it is not a real device. Unix only: on Windows rig runs `adb.exe`, which
//! a script cannot stand in for.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use rig_android::{Android, DeviceKind};
use rig_proto::methods::{UiAction, UiTarget};
use tokio::sync::mpsc;

struct Phone {
    dir: tempfile::TempDir,
    android: Android,
}

const SERIAL: &str = "R58M123ABC";

impl Phone {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let tools = dir.path().join("platform-tools");
        std::fs::create_dir(&tools).unwrap();
        // A link, not a copy: running a file just written can fail with
        // "Text file busy" while other tests start processes.
        let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake-adb");
        std::os::unix::fs::symlink(scripts.join("adb"), tools.join("adb")).unwrap();
        let build_tools = dir.path().join("build-tools").join("34.0.0");
        std::fs::create_dir_all(&build_tools).unwrap();
        std::os::unix::fs::symlink(scripts.join("aapt2"), build_tools.join("aapt2")).unwrap();
        let android = Android::real(dir.path().to_owned());
        Self { dir, android }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Makes the script behave as `name` says (see its comments).
    fn set(&self, name: &str) {
        std::fs::write(self.file(name), "").unwrap();
    }

    /// The `input` commands the device ran: one line each, arguments
    /// separated by `|`.
    fn inputs(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.file("inputs")).unwrap_or_default();
        let _ = std::fs::remove_file(self.file("inputs"));
        text.lines().map(str::to_owned).collect()
    }

    async fn act(&self, action: UiAction) -> Result<String, String> {
        self.android
            .ui_act(SERIAL, &action)
            .await
            .map_err(|e| e.to_string())
    }
}

#[tokio::test]
async fn hostile_text_stays_text() {
    let phone = Phone::new();
    let owned = phone.file("owned");
    let touch = format!("touch {}", owned.display());
    for text in [
        format!("'; {touch}; '"),
        format!("\"; {touch}; \""),
        format!("$({touch})"),
        format!("`{touch}`"),
        format!("a & {touch} & b | {touch}"),
        format!("\\'; {touch} #"),
        "* ~ $HOME ${PATH} > < ! {a,b} [x]".to_owned(),
    ] {
        phone
            .act(UiAction::Type { text: text.clone() })
            .await
            .unwrap();
        let sent = text.replace(' ', "%s");
        assert_eq!(phone.inputs(), [format!("text|{sent}|")]);
        assert!(!owned.exists(), "{text} ran on the device");
    }
    // `%s` would become a space, so it goes in two calls.
    let percent = "%s".to_owned();
    phone.act(UiAction::Type { text: percent }).await.unwrap();
    assert_eq!(phone.inputs(), ["text|%|", "text|s|"]);
    for text in [format!("a\n{touch}"), "é".to_owned()] {
        phone.act(UiAction::Type { text }).await.unwrap_err();
    }
    // Neither do names of elements, ids or keys reach the shell.
    let hostile = format!("x'; {touch}; '");
    let target = |t: UiTarget| UiAction::Tap { target: t };
    let id = UiTarget {
        id: Some(hostile.clone()),
        ..UiTarget::default()
    };
    phone.act(target(id)).await.unwrap_err();
    phone
        .act(target(UiTarget::by_text(&hostile)))
        .await
        .unwrap_err();
    phone
        .act(UiAction::Press { key: hostile })
        .await
        .unwrap_err();
    assert!(phone.inputs().is_empty());
    assert!(!owned.exists());
}

#[tokio::test]
async fn reads_and_drives_a_phone() {
    let phone = Phone::new();
    let devices = phone.android.devices().await.unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, SERIAL);
    assert_eq!(devices[0].name, "Fake Phone");
    assert_eq!(devices[0].kind, DeviceKind::Physical);
    assert_eq!(devices[0].state, "Booted");
    assert_eq!(
        phone.android.device(SERIAL).await.unwrap().as_ref(),
        Some(&devices[0])
    );
    assert_eq!(phone.android.device("other").await.unwrap(), None);

    let tree = phone.android.ui_snapshot(SERIAL, true).await.unwrap();
    assert_eq!(tree.app, "dev.rig.hellorig");
    assert_eq!((tree.screen.width, tree.screen.height), (1080.0, 2400.0));
    assert_eq!(tree.elements[1].label, "Tapped 0 times");
    let left: Vec<_> = std::fs::read_dir(phone.dir.path())
        .unwrap()
        .flatten()
        .filter(|f| f.file_name().to_string_lossy().ends_with(".xml"))
        .collect();
    assert!(left.is_empty(), "the dump is deleted: {left:?}");

    let tapped = phone
        .act(UiAction::Tap {
            target: UiTarget::by_ref("e2"),
        })
        .await;
    assert_eq!(tapped.unwrap(), "tapped button \"Tapped 0 times\"");
    assert_eq!(phone.inputs(), ["tap|540|463|"]);

    // A foldable's warning before the picture is dropped.
    let png = phone.android.screenshot(SERIAL).await.unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
}

#[tokio::test]
async fn a_screen_that_never_rests_gives_up() {
    let phone = Phone::new();
    phone.set("busy");
    let error = phone.android.ui_snapshot(SERIAL, true).await.unwrap_err();
    assert!(
        error.to_string().contains("the screen keeps changing"),
        "{error}"
    );
    let dumps = std::fs::read_to_string(phone.file("dumps")).unwrap();
    assert_eq!(dumps.lines().count(), 3);
}

#[tokio::test]
async fn phones_in_trouble_say_what_to_do() {
    for (state, says) in [
        ("unauthorized", "Allow USB debugging?"),
        ("offline", "is offline"),
    ] {
        let phone = Phone::new();
        phone.set(state);
        let device = phone.android.device(SERIAL).await.unwrap().unwrap();
        let trouble = device.trouble().unwrap();
        assert!(trouble.contains(says), "{trouble}");
        let (log, _lines) = mpsc::unbounded_channel();
        let boot = phone
            .android
            .boot(&device, Duration::from_secs(5), log)
            .await
            .unwrap_err();
        assert_eq!(boot.to_string(), trouble);
        for error in [
            phone.android.screenshot(SERIAL).await.unwrap_err(),
            phone.android.ui_snapshot(SERIAL, true).await.unwrap_err(),
            phone.android.stop(SERIAL, "a.b").await.unwrap_err(),
        ] {
            assert!(error.to_string().contains(says), "{error}");
        }
    }
}

#[tokio::test]
async fn runs_an_app_until_it_stops_or_the_phone_goes() {
    let phone = Phone::new();
    let apk = Path::new("app-debug.apk");
    let launch = async || {
        let mut app = phone.android.install_and_launch(SERIAL, apk).await.unwrap();
        assert_eq!(app.pid, 4242);
        let first = tokio::time::timeout(Duration::from_secs(20), app.output.recv()).await;
        assert_eq!(
            first.unwrap().as_deref(),
            Some("HelloRig: HelloRig started")
        );
        app
    };
    let rest = async |app: &mut rig_android::Launched| {
        tokio::time::timeout(Duration::from_secs(30), app.output.recv())
            .await
            .expect("the run ends")
    };

    let mut app = launch().await;
    // The screen is woken, and `$Inner` is not taken for a variable.
    assert_eq!(phone.inputs(), ["keyevent|KEYCODE_WAKEUP|"]);
    let am = std::fs::read_to_string(phone.file("am")).unwrap();
    let start = "start|-W|-n|dev.rig.hellorig/dev.rig.hellorig.Main$Inner|";
    assert!(am.lines().any(|l| l == start), "{am}");
    phone
        .android
        .stop(SERIAL, "dev.rig.hellorig")
        .await
        .unwrap();
    assert_eq!(rest(&mut app).await, None);

    let mut app = launch().await;
    phone.set("dropped");
    let last = rest(&mut app).await.unwrap();
    assert!(last.contains("the app may still be running"), "{last}");
    std::fs::remove_file(phone.file("dropped")).unwrap();

    let mut app = launch().await;
    phone.set("gone");
    let last = rest(&mut app).await.unwrap();
    assert!(
        last.contains("lost the device: R58M123ABC is not connected any more"),
        "{last}"
    );
    assert_eq!(rest(&mut app).await, None);
}

#[tokio::test]
async fn a_refused_install_says_what_to_do() {
    let phone = Phone::new();
    phone.set("refused");
    let launched = phone
        .android
        .install_and_launch(SERIAL, Path::new("app-debug.apk"))
        .await;
    let error = launched.err().unwrap().to_string();
    assert!(error.contains("uninstall it there first"), "{error}");
}
