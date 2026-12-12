//! Which of `rigd`'s environment variables agents do not inherit.
//!
//! `rigd` is often started from another tool's terminal: an IDE, another
//! agent, a terminal multiplexer. Those tools mark their terminals with
//! variables that identify the session and sometimes carry its tokens. An
//! agent runs in rig's own terminal, so passing them on would make the agent
//! believe it is inside that tool (Claude Code, for one, turns off transcript
//! saving when it sees a parent session) and would leak the tokens.
//!
//! The list names session markers only. User settings such as
//! `CLAUDE_CONFIG_DIR` or `ANTHROPIC_API_KEY` still reach agents.

/// Exact names, or prefixes ending in `*`; matched without regard to case.
pub const AGENT_ENV_DENYLIST: &[&str] = &[
    // Claude Code and the Agent SDK
    "CLAUDECODE",
    "CLAUDE_CODE_*",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "CLAUDE_AGENT_SDK_*",
    // Orca
    "ORCA_*",
    // VS Code and its forks' integrated terminals
    "VSCODE_*",
    // The terminal rigd was started in
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "TERM_SESSION_ID",
    "WT_SESSION",
    "WT_PROFILE_ID",
    "ITERM_SESSION_ID",
    "ITERM_PROFILE",
    "KITTY_WINDOW_ID",
    "KITTY_PID",
    "WEZTERM_*",
    "ALACRITTY_*",
    "TMUX",
    "TMUX_PANE",
    "STY",
    "WINDOW",
];

/// Defaults that Claude Code's tool shell sets for its own non-interactive
/// commands. In an agent's interactive terminal they do harm: `GIT_EDITOR=true`
/// makes `git commit` without `-m` save an empty message, `NO_COLOR` turns
/// colour off. Removed only when `rigd` itself runs in such a shell (see
/// [`started_from_claude_tool_shell`]); otherwise they are the user's own.
pub const CLAUDE_TOOL_SHELL_DEFAULTS: &[&str] = &[
    "NO_COLOR",
    "FORCE_HYPERLINK",
    "GIT_EDITOR",
    "GIT_TERMINAL_PROMPT",
    "GCM_INTERACTIVE",
    "PYTHONIOENCODING",
    "POWERLEVEL9K_DISABLE_CONFIGURATION_WIZARD",
    "COREPACK_ENABLE_AUTO_PIN",
    "PSExecutionPolicyPreference",
];

/// True when `rigd` was started from a Claude Code tool shell.
pub fn started_from_claude_tool_shell() -> bool {
    std::env::vars_os().any(|(key, _)| key.eq_ignore_ascii_case("CLAUDECODE"))
}

/// The deny list as owned patterns, for [`rig_agent::SpawnOptions`].
pub fn agent_env_denylist() -> Vec<String> {
    denylist(started_from_claude_tool_shell())
}

fn denylist(from_claude_tool_shell: bool) -> Vec<String> {
    let extra: &[&str] = if from_claude_tool_shell {
        CLAUDE_TOOL_SHELL_DEFAULTS
    } else {
        &[]
    };
    AGENT_ENV_DENYLIST
        .iter()
        .chain(extra)
        .map(|s| (*s).to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_shell_defaults_only_go_when_started_from_one() {
        assert!(!rig_agent::env_matches("GIT_EDITOR", &denylist(false)));
        assert!(!rig_agent::env_matches("NO_COLOR", &denylist(false)));
        assert!(rig_agent::env_matches("GIT_EDITOR", &denylist(true)));
        assert!(rig_agent::env_matches("no_color", &denylist(true)));
    }

    #[test]
    fn denylist_covers_the_variables_seen_on_windows() {
        let list = denylist(false);
        for name in [
            "CLAUDECODE",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_CODE_CHILD_SESSION",
            "CLAUDE_CODE_MESSAGING_TOKEN",
            "CLAUDE_PID",
            "CLAUDE_EFFORT",
            "ORCA_HOOK_TOKEN",
            "TERM_PROGRAM",
            "WT_SESSION",
        ] {
            assert!(rig_agent::env_matches(name, &list), "{name}");
        }
        // User settings and credentials agents need are kept.
        for name in [
            "PATH",
            "HOME",
            "USERPROFILE",
            "ANTHROPIC_API_KEY",
            "CLAUDE_CONFIG_DIR",
            "LANG",
        ] {
            assert!(!rig_agent::env_matches(name, &list), "{name}");
        }
    }
}
