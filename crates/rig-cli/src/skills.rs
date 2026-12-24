//! `rig skills`: task guides for coding agents (the open SKILL.md format,
//! <https://agentskills.io>), kept in skills/ and embedded in the binary.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::ValueEnum;

use crate::new::git;

struct Skill {
    name: &'static str,
    text: &'static str,
}

macro_rules! skills {
    ($($name:literal),* $(,)?) => {
        &[$(Skill {
            name: $name,
            text: include_str!(concat!("../../../skills/", $name, "/SKILL.md")),
        }),*]
    };
}

const SKILLS: &[Skill] = skills![
    "port-kotlin-to-swift",
    "port-swift-to-kotlin",
    "test-app-with-rig",
];

/// Beside each SKILL.md: the hash of the text rig wrote, which tells a file
/// the user changed from one an older rig installed.
const STAMP: &str = ".rig-skill";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Agent {
    /// Claude Code: .claude/skills.
    Claude,
    /// Codex: .agents/skills.
    Codex,
}

impl Skill {
    fn description(&self) -> &'static str {
        self.text
            .lines()
            .find_map(|line| line.strip_prefix("description: "))
            .unwrap_or_default()
    }
}

pub fn list() {
    for skill in SKILLS {
        println!("{}\n    {}", skill.name, skill.description());
    }
    println!("\nInstall them with `rig skills install` (this project) or `--user` (all of them).");
}

pub struct InstallOptions {
    /// Which ones; empty for all.
    pub names: Vec<String>,
    /// For every project of this user, not just this one.
    pub user: bool,
    /// Empty for every agent rig knows.
    pub agents: Vec<Agent>,
    pub force: bool,
}

pub fn install(options: InstallOptions) -> anyhow::Result<()> {
    let skills = choose(&options.names)?;
    let agents = if options.agents.is_empty() {
        Agent::value_variants()
    } else {
        &options.agents
    };
    let mut kept = 0;
    for agent in agents {
        let folder = if options.user {
            let home = dirs::home_dir().context("cannot find your home folder")?;
            let claude = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty());
            user_folder(*agent, &home, claude.map(PathBuf::from))
        } else {
            let cwd = std::env::current_dir().context("cannot read the working folder")?;
            project_folder(*agent, &project_root(&cwd))
        };
        for skill in &skills {
            let dir = folder.join(skill.name);
            let outcome = install_one(&dir, skill.text, options.force)
                .with_context(|| format!("cannot install {}", dir.display()))?;
            let what = match outcome {
                Outcome::Installed => "Installed",
                Outcome::Updated => "Updated",
                Outcome::Unchanged => "Up to date:",
                Outcome::Kept => {
                    kept += 1;
                    "Kept your changed"
                }
            };
            println!("{what} {}", dir.join("SKILL.md").display());
        }
    }
    if kept > 0 {
        bail!("{kept} changed by you and not replaced; --force replaces them");
    }
    println!("The skills use rig's MCP tools; to add them to an agent:");
    println!("  claude mcp add rig -- rig mcp");
    println!("  codex mcp add rig -- rig mcp");
    Ok(())
}

fn choose(names: &[String]) -> anyhow::Result<Vec<&'static Skill>> {
    if names.is_empty() {
        return Ok(SKILLS.iter().collect());
    }
    names
        .iter()
        .map(|name| {
            SKILLS
                .iter()
                .find(|skill| skill.name == name)
                .with_context(|| {
                    let all: Vec<_> = SKILLS.iter().map(|skill| skill.name).collect();
                    format!("no skill {name:?}; there are: {}", all.join(", "))
                })
        })
        .collect()
}

/// The checkout holding `dir` (both agents look for skills from the working
/// folder up to there), else `dir`.
fn project_root(dir: &Path) -> PathBuf {
    match git(dir, &["rev-parse", "--show-toplevel"]) {
        // Git prints `C:/x` on Windows; the components make it native.
        Ok(root) if !root.is_empty() => Path::new(&root).components().collect(),
        _ => dir.to_owned(),
    }
}

fn project_folder(agent: Agent, root: &Path) -> PathBuf {
    match agent {
        Agent::Claude => root.join(".claude").join("skills"),
        Agent::Codex => root.join(".agents").join("skills"),
    }
}

/// `claude_config` is `CLAUDE_CONFIG_DIR`, which moves `~/.claude`.
fn user_folder(agent: Agent, home: &Path, claude_config: Option<PathBuf>) -> PathBuf {
    match (agent, claude_config) {
        (Agent::Claude, Some(config)) => config.join("skills"),
        _ => project_folder(agent, home),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Installed,
    Updated,
    Unchanged,
    Kept,
}

fn install_one(dir: &Path, text: &str, force: bool) -> std::io::Result<Outcome> {
    let file = dir.join("SKILL.md");
    let stamp = dir.join(STAMP);
    let wanted = hash(text.as_bytes());
    let current = match std::fs::read(&file) {
        Ok(bytes) => Some(hash(&bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let outcome = match current {
        None => Outcome::Installed,
        Some(current) if current == wanted => Outcome::Unchanged,
        Some(current) => {
            let ours = std::fs::read_to_string(&stamp).is_ok_and(|s| s.trim() == current);
            if !ours && !force {
                return Ok(Outcome::Kept);
            }
            Outcome::Updated
        }
    };
    if outcome != Outcome::Unchanged {
        std::fs::create_dir_all(dir)?;
        std::fs::write(&file, text.replace("\r\n", "\n"))?;
    }
    // A cloned repository may hold a link here: replace it, not its target.
    if stamp.is_symlink() {
        std::fs::remove_file(&stamp)?;
    }
    std::fs::write(&stamp, format!("{wanted}\n"))?;
    Ok(outcome)
}

/// Of the text with LF line endings: git may check it out with CRLF.
fn hash(text: &[u8]) -> String {
    let text = String::from_utf8_lossy(text).replace("\r\n", "\n");
    blake3::hash(text.as_bytes()).to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The limits of <https://agentskills.io/specification>.
    #[test]
    fn skills_follow_the_format() {
        for skill in SKILLS {
            let text = skill.text.replace("\r\n", "\n");
            let (front, body) = text
                .strip_prefix("---\n")
                .and_then(|rest| rest.split_once("\n---\n"))
                .unwrap_or_else(|| panic!("{}: no front matter", skill.name));
            let keys: Vec<_> = front
                .lines()
                .map(|line| line.split_once(": ").unwrap().0)
                .collect();
            assert_eq!(keys, ["name", "description"]);
            assert!(front.starts_with(&format!("name: {}\n", skill.name)));
            let description = skill.description();
            assert!((1..=1024).contains(&description.chars().count()));
            // Plain YAML text, without quotes: these would end it.
            assert!(!description.contains(": ") && !description.contains(" #"));
            assert!(body.lines().count() < 500);
        }
    }

    #[test]
    fn every_skill_is_embedded() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
        let mut names: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_dir())
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let embedded: Vec<_> = SKILLS.iter().map(|skill| skill.name).collect();
        assert_eq!(embedded, names);
        assert_eq!(choose(&[]).unwrap().len(), SKILLS.len());
        assert_eq!(choose(&["test-app-with-rig".into()]).unwrap().len(), 1);
        assert!(choose(&["nope".into()]).is_err());
    }

    #[test]
    fn folders_are_the_agents_own() {
        let home = Path::new("home");
        let claude = home.join(".claude").join("skills");
        let codex = home.join(".agents").join("skills");
        assert_eq!(project_folder(Agent::Claude, home), claude);
        assert_eq!(project_folder(Agent::Codex, home), codex);
        assert_eq!(user_folder(Agent::Claude, home, None), claude);
        let moved = Some(PathBuf::from("work"));
        assert_eq!(
            user_folder(Agent::Claude, home, moved.clone()),
            Path::new("work").join("skills")
        );
        assert_eq!(user_folder(Agent::Codex, home, moved), codex);
    }

    #[test]
    fn a_project_is_its_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let sub = tmp.path().join("ios");
        std::fs::create_dir(&sub).unwrap();
        git(tmp.path(), &["init", "--quiet"]).unwrap();
        assert_eq!(
            std::fs::canonicalize(project_root(&sub)).unwrap(),
            std::fs::canonicalize(tmp.path()).unwrap()
        );
    }

    #[test]
    fn changed_files_are_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("skills").join("x");
        let file = dir.join("SKILL.md");
        let read = || std::fs::read_to_string(&file).unwrap();

        assert_eq!(
            install_one(&dir, "one\n", false).unwrap(),
            Outcome::Installed
        );
        assert_eq!(
            install_one(&dir, "one\n", false).unwrap(),
            Outcome::Unchanged
        );
        // A newer rig, after git turned the lines to CRLF.
        std::fs::write(&file, "one\r\n").unwrap();
        assert_eq!(install_one(&dir, "two\n", false).unwrap(), Outcome::Updated);
        assert_eq!(read(), "two\n");

        std::fs::write(&file, "mine\n").unwrap();
        assert_eq!(install_one(&dir, "two\n", false).unwrap(), Outcome::Kept);
        assert_eq!(install_one(&dir, "three\n", false).unwrap(), Outcome::Kept);
        assert_eq!(read(), "mine\n");
        assert_eq!(
            install_one(&dir, "three\n", true).unwrap(),
            Outcome::Updated
        );
        assert_eq!(read(), "three\n");

        // A skill of the user's own by the same name.
        std::fs::remove_file(dir.join(STAMP)).unwrap();
        assert_eq!(install_one(&dir, "four\n", false).unwrap(), Outcome::Kept);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_stamp_is_not_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("notes");
        std::fs::write(&target, "keep").unwrap();
        let dir = tmp.path().join("x");
        std::fs::create_dir(&dir).unwrap();
        std::os::unix::fs::symlink(&target, dir.join(STAMP)).unwrap();
        install_one(&dir, "one\n", false).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        assert_eq!(install_one(&dir, "two\n", false).unwrap(), Outcome::Updated);
    }
}
