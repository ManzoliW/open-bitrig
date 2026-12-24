//! `rig new`: a minimal app that builds and runs with rig. The templates
//! are examples/HelloRig and examples/HelloRigAndroid themselves, embedded
//! in the binary, so what CI builds is what people get (decision 022).

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use clap::ValueEnum;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Template {
    /// A SwiftUI app, built on a Mac.
    Ios,
    /// A Kotlin app, built here with Gradle.
    Android,
}

/// Paths in an example (with `/`) and their contents.
type Files = &'static [(&'static str, &'static [u8])];

macro_rules! embed {
    ($example:literal: $($path:literal),* $(,)?) => {
        &[$((
            $path,
            include_bytes!(concat!("../../../examples/", $example, "/", $path)).as_slice(),
        )),*]
    };
}

const IOS: Files = embed!("HelloRig":
    ".gitignore",
    "HelloRig.xcodeproj/project.pbxproj",
    "HelloRig.xcodeproj/xcshareddata/xcschemes/HelloRig.xcscheme",
    "HelloRig/ContentView.swift",
    "HelloRig/HelloRigApp.swift",
);

const ANDROID: Files = embed!("HelloRigAndroid":
    ".gitattributes",
    ".gitignore",
    "app/build.gradle.kts",
    "app/src/main/AndroidManifest.xml",
    "app/src/main/java/dev/rig/hellorig/MainActivity.kt",
    "build.gradle.kts",
    "gradle.properties",
    "gradle/wrapper/gradle-wrapper.jar",
    "gradle/wrapper/gradle-wrapper.properties",
    "gradlew",
    "gradlew.bat",
    "settings.gradle.kts",
);

/// Where the Android example keeps its Kotlin package.
const ANDROID_PACKAGE: &str = "app/src/main/java/dev/rig/hellorig/";

const MAX_NAME: usize = 50;
const MAX_ID: usize = 155;
/// Android before 8 allows no longer log tag.
const MAX_LOG_TAG: usize = 23;

/// Identifiers that clash: folders Windows can't create, ones the
/// template's .gitignore leaves out, and Apple's modules that SwiftUI brings
/// in (an app module called `Security` doesn't compile).
const RESERVED: &[&str] = &[
    "con",
    "prn",
    "aux",
    "nul",
    "com1",
    "com2",
    "com3",
    "com4",
    "com5",
    "com6",
    "com7",
    "com8",
    "com9",
    "lpt1",
    "lpt2",
    "lpt3",
    "lpt4",
    "lpt5",
    "lpt6",
    "lpt7",
    "lpt8",
    "lpt9",
    "build",
    "deriveddata",
    "xcuserdata",
    "app",
    "accessibility",
    "appkit",
    "applicationservices",
    "cfnetwork",
    "colorsync",
    "combine",
    "coredata",
    "corefoundation",
    "coregraphics",
    "coreimage",
    "coreservices",
    "coretext",
    "coretransferable",
    "corevideo",
    "cups",
    "darwin",
    "datadetection",
    "developertoolssupport",
    "diskarbitration",
    "dispatch",
    "fileprovider",
    "foundation",
    "imageio",
    "iokit",
    "iosurface",
    "mach",
    "macho",
    "metal",
    "objectivec",
    "observation",
    "opengl",
    "opengles",
    "oslog",
    "quartzcore",
    "security",
    "spatial",
    "swift",
    "swiftshims",
    "swiftui",
    "swiftuicore",
    "symbols",
    "system",
    "testing",
    "uikit",
    "uiutilities",
    "uniformtypeidentifiers",
    "usernotifications",
    "xctest",
    "xpc",
];
/// How many of [`RESERVED`] are Windows device names.
const WINDOWS_DEVICES: usize = 22;

const JAVA_KEYWORDS: &[&str] = &[
    "abstract",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "false",
    "final",
    "finally",
    "float",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "true",
    "try",
    "void",
    "volatile",
    "while",
];
/// Kotlin's hard keywords that Java allows in a package name: fine there
/// between backticks (`in.co.shop` is a common prefix).
const KOTLIN_KEYWORDS: &[&str] = &[
    "as",
    "fun",
    "in",
    "is",
    "object",
    "typealias",
    "typeof",
    "val",
    "var",
    "when",
];

pub fn new(
    name: &str,
    template: Template,
    id: Option<&str>,
    path: Option<PathBuf>,
) -> anyhow::Result<()> {
    let app = App::new(name, template, id)?;
    let dir = path.unwrap_or_else(|| app.folder().into());
    app.write(&dir)?;

    let platform = match template {
        Template::Ios => "iOS",
        Template::Android => "Android",
    };
    println!(
        "Created {} ({platform}, {}) in {}",
        app.name,
        app.id,
        dir.display()
    );
    if id.is_none() {
        println!(
            "{} is a placeholder: pass --id, or change it before you publish the app.",
            app.id
        );
    }
    git_note(&dir, template);
    let shown = dir.display().to_string();
    let shown = if shown.contains(char::is_whitespace) {
        format!("\"{shown}\"")
    } else {
        shown
    };
    match template {
        Template::Ios => println!("Run it: rig run {shown}"),
        Template::Android => println!("Run it: rig run {shown} --target android-emu"),
    }
    Ok(())
}

/// Puts the project in a git repository, which rig needs to sync it to a
/// Mac and for agents; says so when that takes a hand.
fn git_note(dir: &Path, template: Template) {
    let created = match ensure_repository(dir) {
        Ok(created) => created,
        Err(e) => {
            println!("No git repository ({e}); rig needs one: run `git init` in the folder.");
            return;
        }
    };
    // Git on Windows records no executable bit by itself, and without it
    // `./gradlew` fails on every other machine.
    if cfg!(windows) && template == Template::Android && !(created && stage_gradlew(dir).is_ok()) {
        println!("Before you commit: git add --chmod=+x gradlew");
    }
}

/// Makes `dir` a git repository unless it is in one; returns whether it did.
fn ensure_repository(dir: &Path) -> anyhow::Result<bool> {
    if git(dir, &["rev-parse", "--is-inside-work-tree"]).is_ok_and(|out| out == "true") {
        return Ok(false);
    }
    git(dir, &["init", "--quiet"])?;
    Ok(true)
}

fn stage_gradlew(dir: &Path) -> anyhow::Result<()> {
    git(dir, &["add", "--chmod=+x", "--", "gradlew"]).map(drop)
}

/// Runs git in `dir`; its trimmed output.
pub fn git(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .context("cannot run git")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// What the template's names become.
#[derive(Debug)]
struct App {
    template: Template,
    /// As people see it: `Café Münster`.
    name: String,
    /// For targets, modules and types: `CafeMunster`.
    ident: String,
    /// Bundle or application ID.
    id: String,
}

impl App {
    fn new(name: &str, template: Template, id: Option<&str>) -> anyhow::Result<Self> {
        let name = name.trim();
        check_name(name)?;
        let ident = identifier(name);
        let id = match id {
            Some(id) => {
                check_id(id, template)?;
                id.to_owned()
            }
            None => {
                let mut last = ident.to_ascii_lowercase();
                if JAVA_KEYWORDS.contains(&last.as_str()) {
                    last.push_str("app");
                }
                format!("com.example.{last}")
            }
        };
        Ok(Self {
            template,
            name: name.to_owned(),
            ident,
            id,
        })
    }

    /// The new folder: the name when that is safe everywhere, else the
    /// identifier (Gradle on Windows refuses non-ASCII paths).
    fn folder(&self) -> &str {
        let safe = self.name.starts_with(|c: char| c.is_ascii_alphanumeric())
            && !self.name.ends_with('.')
            && self
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
            // Windows reserves `con.x` too.
            && !is_windows_device(self.name.split('.').next().unwrap_or_default());
        if safe { &self.name } else { &self.ident }
    }

    fn write(&self, dir: &Path) -> anyhow::Result<()> {
        match std::fs::read_dir(dir) {
            Ok(mut entries) => {
                if entries.next().is_some() {
                    bail!(
                        "{} is not empty; give another folder: rig new <name> <path>",
                        dir.display()
                    );
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(e).with_context(|| format!("cannot use {}", dir.display()));
            }
        }
        for (path, bytes) in self.files() {
            let file = path.split('/').fold(dir.to_owned(), |at, p| at.join(p));
            write_new(&file, &bytes, path == "gradlew")
                .with_context(|| format!("cannot write {}", file.display()))?;
        }
        Ok(())
    }

    /// The project's files, with `/` in their paths.
    fn files(&self) -> Vec<(String, Vec<u8>)> {
        let (files, changes) = match self.template {
            Template::Ios => (IOS, self.ios_changes()),
            Template::Android => (ANDROID, self.android_changes()),
        };
        files
            .iter()
            .map(|(path, bytes)| {
                let to = match path.strip_prefix(ANDROID_PACKAGE) {
                    Some(file) => {
                        format!("app/src/main/java/{}/{file}", self.id.replace('.', "/"))
                    }
                    None => path.replace("HelloRig", &self.ident),
                };
                (to, contents(path, bytes, &changes))
            })
            .collect()
    }

    fn ios_changes(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                "INFOPLIST_KEY_CFBundleDisplayName = HelloRig;",
                format!("INFOPLIST_KEY_CFBundleDisplayName = \"{}\";", self.name),
            ),
            // Quoted: an ID may hold a hyphen.
            ("dev.rig.HelloRig", format!("\"{}\"", self.id)),
            ("Hello, rig!", format!("Hello, {}!", self.name)),
            (
                "Built on a Mac, driven from anywhere.",
                "Edit ContentView.swift, then run it again.".to_owned(),
            ),
            ("HelloRig", self.ident.clone()),
        ]
    }

    fn android_changes(&self) -> Vec<(&'static str, String)> {
        let package = self
            .id
            .split('.')
            .map(|part| {
                if KOTLIN_KEYWORDS.contains(&part) {
                    format!("`{part}`")
                } else {
                    part.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(".");
        let tag = &self.ident[..self.ident.len().min(MAX_LOG_TAG)];
        vec![
            ("package dev.rig.hellorig", format!("package {package}")),
            ("dev.rig.hellorig", self.id.clone()),
            (
                "android:label=\"HelloRig\"",
                format!("android:label=\"{}\"", self.name.replace('&', "&amp;")),
            ),
            ("Hello, rig!", format!("Hello, {}!", self.name)),
            (
                "Built anywhere, driven from anywhere.",
                "Edit MainActivity.kt, then run it again.".to_owned(),
            ),
            ("Log.i(\"HelloRig\"", format!("Log.i(\"{tag}\"")),
            ("under the tag HelloRig", format!("under the tag {tag}")),
            ("HelloRigAndroid", self.ident.clone()),
            ("HelloRig", self.ident.clone()),
        ]
    }
}

/// A template file with the app's names, LF line endings (CRLF for batch
/// files), whatever the checkout rig was built from had.
fn contents(path: &str, bytes: &[u8], changes: &[(&str, String)]) -> Vec<u8> {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) if !path.ends_with(".jar") => text,
        _ => return bytes.to_owned(),
    };
    let text = replace_all(&text.replace("\r\n", "\n"), changes);
    if path.ends_with(".bat") {
        text.replace('\n', "\r\n").into_bytes()
    } else {
        text.into_bytes()
    }
}

/// Replaces in one pass, so an app called `HelloRig 2` is not replaced
/// inside its own name. At one place, the first change listed wins.
fn replace_all(mut text: &str, changes: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    while let Some((at, (from, to))) = changes
        .iter()
        .filter_map(|change| Some((text.find(change.0)?, change)))
        .min_by_key(|(at, _)| *at)
    {
        out.push_str(&text[..at]);
        out.push_str(to);
        text = &text[at + from.len()..];
    }
    out.push_str(text);
    out
}

fn write_new(file: &Path, bytes: &[u8], executable: bool) -> std::io::Result<()> {
    use std::io::Write;

    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o777); // less the umask, as for any new program
    }
    #[cfg(not(unix))]
    let _ = executable;
    options.open(file)?.write_all(bytes)
}

fn check_name(name: &str) -> anyhow::Result<()> {
    if name.is_empty() {
        bail!("the app needs a name");
    }
    if name.chars().count() > MAX_NAME {
        bail!("the name is longer than {MAX_NAME} characters");
    }
    if name.contains(['/', '\\']) {
        bail!("the name can't hold / or \\; the folder goes after it: rig new <name> <path>");
    }
    // They mean something in Swift and Kotlin strings, Xcode settings or
    // Android resources.
    if let Some(c) = name
        .chars()
        .find(|c| c.is_control() || "\"$<>".contains(*c))
    {
        bail!("the name can't hold {c:?}");
    }
    if name.starts_with(['@', '?']) {
        bail!("the name can't start with @ or ?");
    }
    Ok(())
}

/// Checks a bundle ID (iOS) or application ID (Android), which also names
/// the Kotlin package.
fn check_id(id: &str, template: Template) -> anyhow::Result<()> {
    if id.len() > MAX_ID {
        bail!("the ID is longer than {MAX_ID} characters");
    }
    let parts: Vec<&str> = id.split('.').collect();
    if parts.len() < 2 || parts.contains(&"") {
        bail!("{id:?} is not an ID such as com.you.app");
    }
    let ok = |c: char| {
        c.is_ascii_alphanumeric()
            || match template {
                Template::Ios => c == '-',
                Template::Android => c == '_',
            }
    };
    if let Some(c) = id.chars().find(|c| *c != '.' && !ok(*c)) {
        match template {
            Template::Ios => {
                bail!("a bundle ID holds only letters, digits, hyphens and dots, not {c:?}")
            }
            Template::Android => {
                bail!(
                    "an application ID holds only letters, digits, underscores and dots, not {c:?}"
                )
            }
        }
    }
    if template == Template::Android {
        for part in parts {
            if !part.starts_with(|c: char| c.is_ascii_alphabetic()) {
                bail!("each part of an application ID starts with a letter: {part:?} doesn't");
            }
            if JAVA_KEYWORDS.contains(&part) {
                bail!("{part:?} is a Java keyword, which can't be part of an application ID");
            }
            if is_windows_device(part) {
                bail!("{part:?} can't be a folder on Windows, so not part of an application ID");
            }
        }
    }
    Ok(())
}

fn is_windows_device(name: &str) -> bool {
    RESERVED[..WINDOWS_DEVICES].contains(&name.to_ascii_lowercase().as_str())
}

/// An ASCII name for targets, modules and types: `my café 2` is `MyCafe2`.
fn identifier(name: &str) -> String {
    let mut out = String::new();
    let mut word_start = true;
    for c in name.chars() {
        // Combining accents (as macOS spells file names) and apostrophes
        // don't end a word.
        if ('\u{300}'..='\u{36f}').contains(&c) || "'\u{2019}".contains(c) {
            continue;
        }
        let ascii = to_ascii(c);
        for a in ascii.chars() {
            out.push(if word_start {
                a.to_ascii_uppercase()
            } else {
                a
            });
            word_start = false;
        }
        if ascii.is_empty() {
            word_start = true;
        }
    }
    if out.is_empty() {
        // Nothing to go by, such as a name in Japanese.
        return "MyApp".to_owned();
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert_str(0, "App");
    }
    if RESERVED.contains(&out.to_ascii_lowercase().as_str()) {
        out.push_str("App");
    }
    out
}

/// A letter or digit in ASCII, without its accent; empty for anything else.
fn to_ascii(c: char) -> String {
    if c.is_ascii_alphanumeric() {
        return c.to_string();
    }
    let ascii = match c.to_lowercase().next().unwrap_or(c) {
        'à'..='å' | 'ā' | 'ă' | 'ą' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => "e",
        'ğ' => "g",
        'i' | 'ì'..='ï' | 'ī' | 'į' | 'ı' => "i",
        'ł' | 'ľ' => "l",
        'ñ' | 'ń' | 'ň' => "n",
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => "o",
        'œ' => "oe",
        'ř' => "r",
        'ś' | 'š' | 'ş' | 'ș' => "s",
        'ß' => "ss",
        'ť' | 'ţ' | 'ț' => "t",
        'þ' => "th",
        'ù'..='ü' | 'ū' | 'ů' | 'ű' | 'ų' => "u",
        'ý' | 'ÿ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        _ => "",
    };
    if c.is_uppercase() {
        ascii.to_ascii_uppercase()
    } else {
        ascii.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: &[&str] = &[
        "Hello",
        "Café Münster & Söhne",
        "日本語",
        "2048",
        "Rig's",
        "Build",
        "A name that is as long as a name for an app can be",
    ];

    /// The project `rig new` writes, as (path, text); the jar has no text.
    fn read(dir: &Path) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                out.extend(
                    read(&path)
                        .into_iter()
                        .map(|(p, t)| (format!("{name}/{p}"), t)),
                );
            } else {
                let text = String::from_utf8(std::fs::read(&path).unwrap()).unwrap_or_default();
                out.push((name, text));
            }
        }
        out
    }

    fn text<'a>(files: &'a [(String, String)], path: &str) -> &'a str {
        &files
            .iter()
            .find(|(p, _)| p == path)
            .unwrap_or_else(|| panic!("no {path} in {files:?}"))
            .1
    }

    #[test]
    fn identifiers_are_safe() {
        for (name, ident) in [
            ("Hello", "Hello"),
            ("my cool-app", "MyCoolApp"),
            ("Café Münster", "CafeMunster"),
            ("Cafe\u{301} Olá", "CafeOla"),
            ("ÉCOLE", "ECOLE"),
            ("Straße", "Strasse"),
            ("Rig's", "Rigs"),
            ("日本語", "MyApp"),
            ("日本 Go", "Go"),
            ("🎉", "MyApp"),
            ("2048", "App2048"),
            ("con", "ConApp"),
            ("SwiftUI", "SwiftUIApp"),
            ("Security", "SecurityApp"),
            ("Core Data", "CoreDataApp"),
            ("build", "BuildApp"),
        ] {
            assert_eq!(identifier(name), ident, "{name}");
        }
        assert_eq!(RESERVED[WINDOWS_DEVICES - 1], "lpt9");
    }

    #[test]
    fn folders_keep_simple_names() {
        for (name, folder) in [
            ("hello-world", "hello-world"),
            ("My App", "MyApp"),
            ("Olá", "Ola"),
            ("..", "MyApp"),
            ("nul", "NulApp"),
            ("con.x", "ConX"),
        ] {
            let app = App::new(name, Template::Ios, None).unwrap();
            assert_eq!(app.folder(), folder, "{name}");
        }
    }

    #[test]
    fn names_and_ids_are_checked() {
        for name in ["", "  ", "a/b", "a\\b", "a\nb", "a\"b", "$(X)", "@string/x"] {
            assert!(App::new(name, Template::Ios, None).is_err(), "{name:?}");
        }
        assert!(check_name(&"é".repeat(MAX_NAME)).is_ok());
        assert!(check_name(&"é".repeat(MAX_NAME + 1)).is_err());

        for id in ["com.you.app", "com.you.2048", "com.my-team.App"] {
            check_id(id, Template::Ios).unwrap();
        }
        for id in [
            "app",
            "com..app",
            ".com.app",
            "com.you.app.",
            "com.you.my_app",
            "com.é.a",
        ] {
            assert!(check_id(id, Template::Ios).is_err(), "{id}");
        }
        for id in ["com.you.app", "in.co.shop", "com.you.my_app2"] {
            check_id(id, Template::Android).unwrap();
        }
        for id in [
            "app",
            "com.my-team.app",
            "com.2048.app",
            "com.new.app",
            "com.con.app",
        ] {
            assert!(check_id(id, Template::Android).is_err(), "{id}");
        }
        // The placeholder is always valid.
        for name in NAMES.iter().chain(&["New", "Class"]) {
            let app = App::new(name, Template::Android, None).unwrap();
            check_id(&app.id, Template::Android).unwrap();
            check_id(&app.id, Template::Ios).unwrap();
        }
    }

    #[test]
    fn ios_projects_are_complete() {
        for name in NAMES {
            let tmp = tempfile::tempdir().unwrap();
            let app = App::new(name, Template::Ios, Some("com.my-team.app")).unwrap();
            let dir = tmp.path().join(app.folder());
            app.write(&dir).unwrap();

            let ident = &app.ident;
            let container = rig_apple::container::find_container(&dir).unwrap();
            assert_eq!(container.name, format!("{ident}.xcodeproj"));

            let files = read(&dir);
            for (path, text) in &files {
                let text = text.replace(app.name.as_str(), "");
                for left in ["HelloRig", "Hello, rig!", "dev.rig"] {
                    assert!(!path.contains(left), "{path}");
                    assert!(!text.contains(left), "{left} is left in {path}");
                }
                assert!(!text.contains('\r'), "{path}");
            }
            let project = text(&files, &format!("{ident}.xcodeproj/project.pbxproj"));
            let name = &app.name;
            for (setting, value) in [
                ("INFOPLIST_KEY_CFBundleDisplayName", name.as_str()),
                ("PRODUCT_BUNDLE_IDENTIFIER", "com.my-team.app"),
            ] {
                let line = format!("{setting} = \"{value}\";");
                assert_eq!(project.matches(&line).count(), 2, "{line}");
            }
            assert!(project.contains(&format!("path = {ident};")));
            text(
                &files,
                &format!("{ident}.xcodeproj/xcshareddata/xcschemes/{ident}.xcscheme"),
            );
            let main = text(&files, &format!("{ident}/{ident}App.swift"));
            assert!(main.contains(&format!("struct {ident}App: App")));
            let view = text(&files, &format!("{ident}/ContentView.swift"));
            assert!(view.contains(&format!("Text(\"Hello, {name}!\")")));

            #[cfg(target_os = "macos")]
            {
                let lint = Command::new("plutil")
                    .arg("-lint")
                    .arg(dir.join(&container.name).join("project.pbxproj"))
                    .output()
                    .unwrap();
                assert!(lint.status.success(), "{lint:?}");
            }
        }
    }

    #[test]
    fn android_projects_are_complete() {
        for name in NAMES {
            let tmp = tempfile::tempdir().unwrap();
            let app = App::new(name, Template::Android, Some("in.co.shop")).unwrap();
            let dir = tmp.path().join(app.folder());
            app.write(&dir).unwrap();

            assert_eq!(
                rig_android::find_project(&dir).unwrap().as_deref(),
                Some("app")
            );

            let files = read(&dir);
            for (path, text) in &files {
                let text = text.replace(&app.name.replace('&', "&amp;"), "");
                let text = text.replace(app.name.as_str(), "");
                for left in ["HelloRig", "hellorig", "Hello, rig!", "dev.rig"] {
                    assert!(!path.contains(left), "{path}");
                    assert!(!text.contains(left), "{left} is left in {path}");
                }
                if path.ends_with(".bat") {
                    assert_eq!(text.matches('\n').count(), text.matches("\r\n").count());
                    assert!(text.contains("\r\n") && !text.contains("\r\r"));
                } else {
                    assert!(!text.contains('\r'), "{path}");
                }
            }
            let gradle = text(&files, "app/build.gradle.kts");
            assert!(gradle.contains("namespace = \"in.co.shop\""));
            assert!(gradle.contains("applicationId = \"in.co.shop\""));
            let settings = text(&files, "settings.gradle.kts");
            assert!(settings.contains(&format!("rootProject.name = \"{}\"", app.ident)));
            let manifest = text(&files, "app/src/main/AndroidManifest.xml");
            let label = app.name.replace('&', "&amp;");
            assert!(manifest.contains(&format!("android:label=\"{label}\"")));
            let main = text(&files, "app/src/main/java/in/co/shop/MainActivity.kt");
            assert!(main.starts_with("package `in`.co.shop\n"));
            assert!(main.contains(&format!("\"Hello, {}!\"", app.name)));
            let tag = main.split("Log.i(\"").nth(1).unwrap();
            assert!(tag.split('"').next().unwrap().len() <= MAX_LOG_TAG);

            let jar = Path::new("gradle")
                .join("wrapper")
                .join("gradle-wrapper.jar");
            assert!(std::fs::read(dir.join(jar)).unwrap().starts_with(b"PK"));

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = |file: &str| dir.join(file).metadata().unwrap().permissions().mode();
                assert_eq!(mode("gradlew") & 0o100, 0o100);
                assert_eq!(mode("gradlew.bat") & 0o111, 0);
            }
        }
    }

    #[test]
    fn never_overwrites() {
        let tmp = tempfile::tempdir().unwrap();
        let app = App::new("Hello", Template::Ios, None).unwrap();
        let dir = tmp.path().join("mine");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), "keep").unwrap();
        let err = app.write(&dir).unwrap_err().to_string();
        assert!(err.contains("not empty"), "{err}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert!(app.write(&dir.join("notes.txt")).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("notes.txt")).unwrap(),
            "keep"
        );
        // An empty folder is fine.
        std::fs::remove_file(dir.join("notes.txt")).unwrap();
        app.write(&dir).unwrap();
    }

    #[test]
    fn makes_a_repository_that_keeps_the_sources() {
        let tmp = tempfile::tempdir().unwrap();
        let app = App::new("Hello", Template::Android, Some("com.build.app")).unwrap();
        app.write(tmp.path()).unwrap();
        assert!(ensure_repository(tmp.path()).unwrap());
        assert!(!ensure_repository(tmp.path()).unwrap());
        stage_gradlew(tmp.path()).unwrap();
        let staged = git(tmp.path(), &["ls-files", "--stage"]).unwrap();
        assert!(staged.starts_with("100755 "), "{staged}");

        std::fs::create_dir_all(tmp.path().join("app").join("build")).unwrap();
        std::fs::write(tmp.path().join("app").join("build").join("x"), "").unwrap();
        let args = ["ls-files", "--others", "--cached", "--exclude-standard"];
        let kept = git(tmp.path(), &args).unwrap();
        // The .gitignore leaves out build output, not a package called build.
        assert_eq!(kept.lines().count(), ANDROID.len(), "{kept}");
        assert!(kept.contains("java/com/build/app/MainActivity.kt"));
    }

    #[test]
    fn names_are_replaced_once() {
        let app = App::new("HelloRig Two", Template::Ios, None).unwrap();
        let text = replace_all("HelloRig: Hello, rig! dev.rig.HelloRig", &app.ios_changes());
        assert_eq!(
            text,
            "HelloRigTwo: Hello, HelloRig Two! \"com.example.hellorigtwo\""
        );
    }

    /// A file added to an example must be embedded, or left out here.
    #[test]
    fn templates_hold_the_whole_examples() {
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        for (example, files, left_out) in [
            ("HelloRig", IOS, &[][..]),
            (
                "HelloRigAndroid",
                ANDROID,
                &["README.md", "planted-error.patch"][..],
            ),
        ] {
            let dir = examples.join(example);
            let Ok(tracked) = git(&dir, &["ls-files"]) else {
                return; // a source archive, without git
            };
            let mut tracked: Vec<&str> =
                tracked.lines().filter(|f| !left_out.contains(f)).collect();
            let mut embedded: Vec<&str> = files.iter().map(|(path, _)| *path).collect();
            tracked.sort_unstable();
            embedded.sort_unstable();
            assert_eq!(embedded, tracked);
        }
    }
}
