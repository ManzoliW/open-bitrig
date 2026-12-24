//! Against the machine's real Android SDK; run by hand:
//! `cargo test -p rig-android --test real_sdk -- --ignored --nocapture`.
//! Boots the AVD named by `RIG_TEST_AVD` (default `Medium_Phone_API_37.0`)
//! and leaves it running.

use std::time::{Duration, Instant};

use rig_android::{Android, DeviceKind};
use tokio::sync::mpsc;

#[tokio::test]
#[ignore = "needs the Android SDK and an AVD; boots an emulator"]
async fn devices_boot_and_screenshot() {
    let android = Android::system().expect("no Android SDK found");
    if let Android::Real { sdk, .. } = &android {
        println!("SDK: {}", sdk.display());
    }
    let devices = android.devices().await.expect("devices");
    println!("devices:");
    for d in &devices {
        println!("  {d:?}");
    }
    let avd = std::env::var("RIG_TEST_AVD").unwrap_or_else(|_| "Medium_Phone_API_37.0".into());
    let device = Android::choose(&devices, Some(&avd)).expect("choose");
    assert_eq!(device.kind, DeviceKind::Emulator);

    let (log, mut log_rx) = mpsc::unbounded_channel();
    let printer = tokio::spawn(async move {
        while let Some(line) = log_rx.recv().await {
            println!("boot: {line}");
        }
    });
    let started = Instant::now();
    let booted = android
        .boot(&device, Duration::from_secs(300), log)
        .await
        .expect("boot");
    printer.await.unwrap();
    println!(
        "booted in {:.1} s: {booted:?}",
        started.elapsed().as_secs_f64()
    );
    assert_eq!(booted.state, "Booted");
    assert!(booted.id.starts_with("emulator-"));
    assert!(booted.runtime.contains("API"), "{}", booted.runtime);

    // Listed once, by serial, now that it runs.
    let devices = android.devices().await.expect("devices again");
    println!("devices after boot:");
    for d in &devices {
        println!("  {d:?}");
    }
    assert!(
        devices
            .iter()
            .any(|d| d.id == booted.id && d.state == "Booted")
    );
    assert!(!devices.iter().any(|d| d.id == format!("avd:{avd}")));

    // The launcher may take a moment after boot_completed to draw.
    let mut png = Vec::new();
    for _ in 0..15 {
        png = android.screenshot(&booted.id).await.expect("screenshot");
        if !one_colour(&png) {
            break;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let (w, h) = size(&png);
    println!("screenshot: {} bytes, {w}x{h}", png.len());
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(!one_colour(&png), "the screen is one colour");
    println!("left {} running", booted.id);
}

/// `aapt2 dump badging` on an APK that ships with the emulator (a skin
/// overlay: a package, no activity). Reads only.
#[tokio::test]
#[ignore = "needs the Android SDK"]
async fn app_id_of_an_sdk_apk() {
    let android = Android::system().expect("no Android SDK found");
    let Android::Real { sdk, .. } = &android else {
        unreachable!()
    };
    let apk = find_apk(&sdk.join("emulator").join("resources"), 0).expect("an APK in the SDK");
    let app = android.app_id(&apk).await.expect("app_id");
    println!("{}: {app:?}", apk.display());
    assert!(app.package.contains('.'), "{}", app.package);
}

fn find_apk(dir: &std::path::Path, depth: usize) -> Option<std::path::PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "apk") {
            return Some(path);
        }
        if path.is_dir()
            && depth < 6
            && let Some(found) = find_apk(&path, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn size(png: &[u8]) -> (u32, u32) {
    let reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .expect("PNG");
    let info = reader.info();
    (info.width, info.height)
}

fn one_colour(png: &[u8]) -> bool {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .expect("PNG");
    let mut buf = vec![0; reader.output_buffer_size().expect("size")];
    let frame = reader.next_frame(&mut buf).expect("frame");
    let px = frame.color_type.samples() * usize::from(frame.bit_depth as u8).div_ceil(8);
    let data = &buf[..frame.buffer_size()];
    let first = &data[..px];
    data.chunks(px).all(|p| p == first)
}
