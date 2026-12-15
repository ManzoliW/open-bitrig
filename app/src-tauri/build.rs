use std::path::PathBuf;

fn main() {
    ensure_sidecar();
    tauri_build::build();
}

/// `tauri_build` copies the bundled rigd (`bundle.externalBin`) next to the
/// app on every build and fails when it is missing. `npm run tauri build`
/// and `npm run tauri dev` build the real one first (`npm run sidecar`);
/// for a plain `cargo build`, `clippy` or `test` an empty placeholder is
/// enough. The app reports an empty rigd as "not bundled"
/// (docs/decisions/011-packaging.md).
fn ensure_sidecar() {
    let triple = std::env::var("TARGET").expect("cargo sets TARGET");
    let exe = if triple.contains("windows") {
        ".exe"
    } else {
        ""
    };
    let path = PathBuf::from("binaries").join(format!("rigd-{triple}{exe}"));
    if !path.exists() {
        std::fs::create_dir_all("binaries").expect("cannot create binaries/");
        std::fs::write(&path, b"").expect("cannot write the rigd placeholder");
        println!(
            "cargo:warning=no bundled rigd yet: wrote an empty {} (run `npm run sidecar` in app/ for a real one)",
            path.display()
        );
    }
}
