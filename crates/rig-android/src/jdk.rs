//! Finding the JDK that Gradle will run on, before Gradle runs.
//!
//! Without one, `gradlew.bat` fails with its own batch-file messages (and
//! on Windows, `cmd.exe`'s errors in the console's code page), which say
//! little about what to do. So rig looks first, the way the wrapper would,
//! and says plainly what is missing and where it looked.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::AndroidError;
use crate::sdk;

/// Where a JDK was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    /// `JAVA_HOME` points at a JDK; Gradle uses it as is.
    JavaHome,
    /// `java` is on `PATH` and `JAVA_HOME` is unset; the wrapper finds it
    /// itself. (Its folder is not made into a `JAVA_HOME`: on Windows that
    /// `java` is often a launcher shim, such as Oracle's `javapath`.)
    OnPath(PathBuf),
    /// No `JAVA_HOME`, no `java` on `PATH`, but Android Studio's bundled
    /// JDK: Gradle gets it as `JAVA_HOME`.
    Studio(PathBuf),
}

/// What the lookup sees; [`Env::current`] for real, made up in tests.
pub(crate) struct Env {
    pub java_home: Option<OsString>,
    pub path: Option<OsString>,
    /// Android Studio's `jbr` folders to try, in order.
    pub studio: Vec<PathBuf>,
}

impl Env {
    pub(crate) fn current() -> Self {
        Self {
            java_home: std::env::var_os("JAVA_HOME"),
            path: std::env::var_os("PATH"),
            studio: studio_places(),
        }
    }
}

/// `JAVA_HOME`, then `java` on `PATH`, then Android Studio's JDK.
pub(crate) fn find(env: &Env) -> Result<Found, AndroidError> {
    let java = sdk::exe("java");
    // An empty JAVA_HOME counts as unset, as it does for the wrapper.
    if let Some(home) = env.java_home.as_ref().filter(|v| !v.is_empty()) {
        let home = Path::new(home);
        if home.join("bin").join(&java).is_file() {
            return Ok(Found::JavaHome);
        }
        // The wrapper would stop here too, with a less helpful message.
        return Err(AndroidError::NoJdk(format!(
            "JAVA_HOME is set to {}, which has no {}; point it at a JDK 17 or newer, or unset it",
            home.display(),
            Path::new("bin").join(&java).display()
        )));
    }
    if let Some(path) = &env.path
        && let Some(found) = std::env::split_paths(path)
            .map(|dir| dir.join(&java))
            .find(|p| p.is_file())
    {
        return Ok(Found::OnPath(found));
    }
    if let Some(jbr) = env
        .studio
        .iter()
        .find(|p| p.join("bin").join(&java).is_file())
    {
        return Ok(Found::Studio(jbr.clone()));
    }
    let mut looked = vec![
        "JAVA_HOME (not set)".to_owned(),
        format!("{java} on PATH (not found)"),
    ];
    looked.extend(env.studio.iter().map(|p| p.display().to_string()));
    Err(AndroidError::NoJdk(format!(
        "Android builds need a JDK 17 or newer: set JAVA_HOME, or install one \
         (Android Studio includes one). Looked at: {}",
        looked.join(", ")
    )))
}

/// Android Studio's bundled JDK (`jbr`) in its usual install folders.
fn studio_places() -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        // The installer's default (all users), then a per-user install
        // (JetBrains Toolbox and the "just me" option).
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        if let Some(base) = var("ProgramFiles") {
            places.push(base.join("Android").join("Android Studio").join("jbr"));
        }
        if let Some(base) = var("LOCALAPPDATA") {
            places.push(base.join("Programs").join("Android Studio").join("jbr"));
        }
    } else if cfg!(target_os = "macos") {
        let app = Path::new("Android Studio.app")
            .join("Contents")
            .join("jbr")
            .join("Contents")
            .join("Home");
        places.push(Path::new("/Applications").join(&app));
        if let Some(home) = dirs::home_dir() {
            places.push(home.join("Applications").join(&app));
        }
    } else {
        for base in ["/opt/android-studio", "/usr/local/android-studio"] {
            places.push(Path::new(base).join("jbr"));
        }
        places.push(Path::new("/snap/android-studio/current/jbr").to_owned());
        if let Some(home) = dirs::home_dir() {
            places.push(home.join("android-studio").join("jbr"));
        }
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder that looks like a JDK home: `bin/java[.exe]`.
    fn fake_jdk(root: &Path, name: &str) -> PathBuf {
        let home = root.join(name);
        std::fs::create_dir_all(home.join("bin")).unwrap();
        std::fs::write(home.join("bin").join(sdk::exe("java")), b"").unwrap();
        home
    }

    fn env(java_home: Option<&Path>, path: &[&Path], studio: &[&Path]) -> Env {
        Env {
            java_home: java_home.map(|p| p.as_os_str().to_owned()),
            path: Some(std::env::join_paths(path).unwrap()),
            studio: studio.iter().map(|p| p.to_path_buf()).collect(),
        }
    }

    #[test]
    fn java_home_wins_when_it_holds_a_jdk() {
        let dir = tempfile::tempdir().unwrap();
        let jdk = fake_jdk(dir.path(), "jdk");
        let other = fake_jdk(dir.path(), "other");
        let found = find(&env(Some(&jdk), &[&other.join("bin")], &[&other])).unwrap();
        assert_eq!(found, Found::JavaHome);
    }

    #[test]
    fn a_wrong_java_home_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("not-a-jdk");
        std::fs::create_dir_all(&empty).unwrap();
        let err = find(&env(Some(&empty), &[], &[])).unwrap_err().to_string();
        assert!(err.contains("JAVA_HOME is set to"), "{err}");
        assert!(err.contains("not-a-jdk"), "{err}");
    }

    #[test]
    fn java_on_path_is_used_without_setting_java_home() {
        let dir = tempfile::tempdir().unwrap();
        let jdk = fake_jdk(dir.path(), "jdk");
        let studio = fake_jdk(dir.path(), "jbr");
        let nothing = dir.path().join("nothing");
        let found = find(&env(None, &[&nothing, &jdk.join("bin")], &[&studio])).unwrap();
        assert_eq!(found, Found::OnPath(jdk.join("bin").join(sdk::exe("java"))));
    }

    #[test]
    fn android_studios_jdk_is_the_last_resort() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("no-studio");
        let jbr = fake_jdk(dir.path(), "jbr");
        let found = find(&env(None, &[], &[&missing, &jbr])).unwrap();
        assert_eq!(found, Found::Studio(jbr));
    }

    #[test]
    fn no_jdk_says_what_to_do_and_where_it_looked() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("no-studio").join("jbr");
        let err = find(&env(None, &[], &[&missing])).unwrap_err().to_string();
        assert!(
            err.contains("Android builds need a JDK 17 or newer"),
            "{err}"
        );
        assert!(err.contains("set JAVA_HOME"), "{err}");
        assert!(err.contains("JAVA_HOME (not set)"), "{err}");
        assert!(err.contains(&missing.display().to_string()), "{err}");
    }

    #[test]
    fn an_empty_java_home_counts_as_unset() {
        let dir = tempfile::tempdir().unwrap();
        let jbr = fake_jdk(dir.path(), "jbr");
        let mut e = env(None, &[], &[&jbr]);
        e.java_home = Some(OsString::new());
        assert_eq!(find(&e).unwrap(), Found::Studio(jbr));
    }
}
