//! macOS: a per-user LaunchAgent.

use std::collections::BTreeMap;
use std::fmt::Write;

use super::{Definition, MARKER, RESTART_SECS};

/// launchd's name for the service. The desktop app's "Open rig at login"
/// uses `rig`, so the two never touch each other's file.
pub const LABEL: &str = "dev.rig.rigd";

/// The file's name in `~/Library/LaunchAgents`.
pub const FILE: &str = "dev.rig.rigd.plist";

/// It becomes rigd itself (`exec`) after leaving a helper that holds the
/// assertion, so launchd still sees rigd's own process and exit status.
const CAFFEINATE: [&str; 2] = ["/usr/bin/caffeinate", "-i"];

/// The LaunchAgent's property list.
///
/// - `KeepAlive` only after a failure: a rigd that was stopped stays stopped.
/// - `ProcessType` `Interactive`: launchd slows other agents' CPU and disk
///   use down, and builds run inside this one.
/// - No `StandardOutPath`: launchd never limits those files, so rigd writes
///   its own log.
pub fn plist(def: &Definition) -> String {
    let mut args = String::new();
    let caffeinate = CAFFEINATE.iter().filter(|_| def.keep_awake).copied();
    for arg in caffeinate
        .chain([def.rigd.as_str()])
        .chain(def.args.iter().map(String::as_str))
    {
        let _ = writeln!(args, "\t\t<string>{}</string>", escape(arg));
    }
    let mut env = String::new();
    for (name, value) in &def.env {
        let _ = writeln!(
            env,
            "\t\t<key>{}</key>\n\t\t<string>{}</string>",
            escape(name),
            escape(value)
        );
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- {MARKER}; `rig service uninstall` removes it. -->
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
{args}	</array>
	<key>EnvironmentVariables</key>
	<dict>
{env}	</dict>
	<key>WorkingDirectory</key>
	<string>{home}</string>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
	</dict>
	<key>ThrottleInterval</key>
	<integer>{RESTART_SECS}</integer>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#,
        home = escape(def.home()),
    )
}

/// Reads back a property list written by [`plist`].
pub fn parse(plist: &str) -> Option<Definition> {
    let mut args = section(plist, "ProgramArguments", "array")?;
    let keep_awake = args.starts_with(&CAFFEINATE.map(str::to_owned));
    if keep_awake {
        args.drain(..CAFFEINATE.len());
    }
    if args.is_empty() {
        return None;
    }
    let env: BTreeMap<String, String> = section(plist, "EnvironmentVariables", "dict")?
        .as_chunks::<2>()
        .0
        .iter()
        .cloned()
        .map(|[name, value]| (name, value))
        .collect();
    Some(Definition {
        rigd: args.remove(0),
        args,
        env,
        keep_awake,
    })
}

/// The texts of the elements in the `<tag>` that follows `<key>name</key>`.
fn section(plist: &str, name: &str, tag: &str) -> Option<Vec<String>> {
    let (_, rest) = plist.split_once(&format!("<key>{name}</key>"))?;
    let (_, rest) = rest.split_once(&format!("<{tag}>"))?;
    let (body, _) = rest.split_once(&format!("</{tag}>"))?;
    let mut texts = Vec::new();
    for line in body.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (_, rest) = line.split_once('>')?;
        let (text, _) = rest.rsplit_once("</")?;
        texts.push(unescape(text));
    }
    Some(texts)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::tests::tricky;

    #[test]
    fn a_plain_agent_reads_as_expected() {
        let def = Definition {
            rigd: "/Users/ana/.cargo/bin/rigd".to_owned(),
            args: vec!["--service".to_owned()],
            env: BTreeMap::from([
                ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
                ("RIG_HOME".to_owned(), "/Users/ana/.rig".to_owned()),
            ]),
            keep_awake: true,
        };
        let text = plist(&def);
        assert!(text.contains(
            "\t<key>ProgramArguments</key>
\t<array>
\t\t<string>/usr/bin/caffeinate</string>
\t\t<string>-i</string>
\t\t<string>/Users/ana/.cargo/bin/rigd</string>
\t\t<string>--service</string>
\t</array>
\t<key>EnvironmentVariables</key>
\t<dict>
\t\t<key>PATH</key>
\t\t<string>/usr/bin:/bin</string>
\t\t<key>RIG_HOME</key>
\t\t<string>/Users/ana/.rig</string>
\t</dict>
\t<key>WorkingDirectory</key>
\t<string>/Users/ana/.rig</string>
"
        ));
        assert!(text.contains(MARKER));
        assert_eq!(parse(&text), Some(def));
    }

    #[test]
    fn tricky_values_survive() {
        let text = plist(&tricky());
        assert!(text.contains("My \"rig\" &amp; co/%n/日本/rigd</string>"));
        assert!(text.contains("/tmp/a $b &lt;c&gt;/config.toml"));
        assert_eq!(parse(&text), Some(tricky()));
    }

    #[test]
    fn other_text_is_not_a_definition() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("<plist><dict></dict></plist>"), None);
    }

    /// Apple's own parser agrees. Reads a file in a temporary folder; it
    /// loads nothing into launchd.
    #[cfg(target_os = "macos")]
    #[test]
    fn plutil_reads_the_same_values() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let mut def = tricky();
        def.keep_awake = true;
        std::fs::write(&file, plist(&def)).unwrap();
        let plutil = |args: &[&str]| {
            let out = std::process::Command::new("/usr/bin/plutil")
                .args(args)
                .arg(&file)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        plutil(&["-lint"]);
        let json: serde_json::Value =
            serde_json::from_str(&plutil(&["-convert", "json", "-o", "-"])).unwrap();
        assert_eq!(json["Label"], LABEL);
        assert_eq!(json["ProgramArguments"][2], def.rigd);
        assert_eq!(json["ProgramArguments"][5], def.args[2]);
        assert_eq!(
            json["EnvironmentVariables"],
            serde_json::to_value(&def.env).unwrap()
        );
        assert_eq!(json["WorkingDirectory"], def.home());
        assert_eq!(json["KeepAlive"]["SuccessfulExit"], false);
        assert_eq!(json["RunAtLoad"], true);
    }
}
