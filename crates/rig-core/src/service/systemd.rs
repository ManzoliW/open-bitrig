//! Linux: a systemd user unit.

use std::collections::BTreeMap;
use std::fmt::Write;

use super::{Definition, MARKER, RESTART_SECS, ServiceError};

/// The unit's name, and its file's in `~/.config/systemd/user`.
pub const UNIT: &str = "rigd.service";

/// Fails when systemd would ignore the unit's `ExecStart=`: however it is
/// quoted, a program's path may not hold these (`string_is_safe` in systemd's
/// load-fragment.c). Arguments and variables may.
pub fn check_program(def: &Definition) -> Result<(), ServiceError> {
    if def.rigd.contains(['"', '\'', '\\']) {
        return Err(ServiceError::SystemdPath(def.rigd.clone()));
    }
    Ok(())
}

/// The unit file. systemd restarts rigd after a failure only: a rigd that
/// was stopped stays stopped.
pub fn unit(def: &Definition) -> String {
    let mut exec = quote(&def.rigd);
    for arg in &def.args {
        // `$` starts a variable in arguments, but not in the program's path
        // or in Environment=.
        let _ = write!(exec, " {}", quote(arg).replace('$', "$$"));
    }
    let mut env = String::new();
    for (name, value) in &def.env {
        let _ = writeln!(env, "Environment={}", quote(&format!("{name}={value}")));
    }
    format!(
        "# {MARKER}; `rig service uninstall` removes it.
[Unit]
Description=rig daemon (rigd)

[Service]
ExecStart={exec}
{env}Restart=on-failure
RestartSec={RESTART_SECS}

[Install]
WantedBy=default.target
"
    )
}

/// Reads back a unit written by [`unit`].
pub fn parse(unit: &str) -> Option<Definition> {
    let exec = unit.lines().find_map(|l| l.strip_prefix("ExecStart="))?;
    let mut words = words(exec)?.into_iter();
    let rigd = words.next()?;
    let mut env = BTreeMap::new();
    for line in unit.lines().filter_map(|l| l.strip_prefix("Environment=")) {
        for word in self::words(line)? {
            let (name, value) = word.split_once('=')?;
            env.insert(name.to_owned(), value.to_owned());
        }
    }
    Some(Definition {
        rigd,
        args: words.map(|w| w.replace("$$", "$")).collect(),
        env,
        keep_awake: false,
    })
}

/// One word in systemd's syntax: double quotes with C-style escapes, and
/// `%` doubled because it starts a specifier.
pub(super) fn quote(word: &str) -> String {
    let escaped = word
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{escaped}\"")
}

/// Undoes [`quote`] for a line of quoted words.
fn words(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut chars = line.trim().chars().peekable();
    while chars.peek().is_some() {
        if chars.next()? != '"' {
            return None;
        }
        let mut word = String::new();
        loop {
            match chars.next()? {
                '"' => break,
                '\\' => word.push(chars.next()?),
                '%' => {
                    chars.next_if_eq(&'%')?;
                    word.push('%');
                }
                c => word.push(c),
            }
        }
        words.push(word);
        while chars.next_if_eq(&' ').is_some() {}
    }
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::tests::tricky;

    #[test]
    fn a_plain_unit_reads_as_expected() {
        let def = Definition {
            rigd: "/home/ana/.cargo/bin/rigd".to_owned(),
            args: vec!["--service".to_owned()],
            env: BTreeMap::from([
                ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
                ("RIG_HOME".to_owned(), "/home/ana/.rig".to_owned()),
            ]),
            keep_awake: false,
        };
        assert_eq!(
            unit(&def),
            r#"# Made by `rig service install`; `rig service uninstall` removes it.
[Unit]
Description=rig daemon (rigd)

[Service]
ExecStart="/home/ana/.cargo/bin/rigd" "--service"
Environment="PATH=/usr/bin:/bin"
Environment="RIG_HOME=/home/ana/.rig"
Restart=on-failure
RestartSec=10

[Install]
WantedBy=default.target
"#
        );
        assert_eq!(parse(&unit(&def)), Some(def));
    }

    #[test]
    fn tricky_values_are_quoted_and_survive() {
        let mut def = tricky();
        assert!(matches!(
            check_program(&def),
            Err(ServiceError::SystemdPath(_))
        ));
        def.rigd = "/home/José/My rig & co/%n/日本/rigd".to_owned();
        assert_eq!(check_program(&def), Ok(()));
        let text = unit(&def);
        assert!(text.contains(
            r#"ExecStart="/home/José/My rig & co/%%n/日本/rigd" "--service" "--config" "/tmp/a $$b <c>/config.toml""#
        ));
        assert!(text.contains(r#"Environment="EXTRA=back\\slash $HOME ${X} %%h""#));
        assert_eq!(parse(&text), Some(def));
    }

    #[test]
    fn other_text_is_not_a_definition() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("ExecStart=/usr/bin/rigd"), None);
        assert_eq!(parse("ExecStart=\"/usr/bin/rigd"), None);
    }
}
