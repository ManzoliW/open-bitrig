//! With `RIG_EMBED_UI` set to a built web UI folder (`app/dist`), its files
//! are compiled into rigd, so an installed rigd serves the UI with no files
//! beside it. Release builds set it; development builds read the UI from
//! disk instead (see src/ui.rs).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=RIG_EMBED_UI");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("embedded_ui.rs");
    let mut code = String::from("pub static FILES: &[(&str, &[u8])] = &[\n");
    if let Some(dir) = std::env::var_os("RIG_EMBED_UI").filter(|d| !d.is_empty()) {
        let dir = std::path::absolute(PathBuf::from(dir)).expect("RIG_EMBED_UI path");
        assert!(
            dir.join("index.html").is_file(),
            "RIG_EMBED_UI={} has no index.html; run `npm run build` in app/",
            dir.display()
        );
        println!("cargo:rerun-if-changed={}", dir.display());
        let mut files = Vec::new();
        walk(&dir, &mut files);
        files.sort();
        for file in files {
            let relative = file
                .strip_prefix(&dir)
                .expect("under the UI folder")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let path = file.to_str().expect("a UTF-8 path");
            writeln!(code, "    ({relative:?}, include_bytes!({path:?})),").unwrap();
        }
    }
    code.push_str("];\n");
    std::fs::write(out, code).expect("write embedded_ui.rs");
}

fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read the UI folder") {
        let path = entry.expect("a UI folder entry").path();
        if path.is_dir() {
            walk(&path, files);
        } else {
            files.push(path);
        }
    }
}
