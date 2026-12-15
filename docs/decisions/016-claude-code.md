# 016: Claude Code terminal integration

The desktop can launch the user's unmodified Claude Code CLI in an agent
terminal and pass an optional `--model` alias. Login, available models and
tool approvals remain under Claude Code's control. The picker offers the
documented Sonnet, Opus and Haiku aliases, plus the CLI's default; it does
not claim that a particular model is available to the user's account.

This uses Anthropic's published CLI, not a copy of its credentials. Anthropic
permits users to sign in to the unmodified binary in a hosting product, but
its [authentication policy](https://code.claude.com/docs/en/legal-and-compliance)
restricts third-party products from offering Claude.ai login or routing
requests using consumer subscription credentials. A structured provider
would need an independently supported authentication and billing design.

On desktop launch the daemon finds Anthropic's standard `~/.local/bin/claude`
installation when present; it does not modify PATH. Automatically named
agent branches start at the selected project's committed checkout HEAD unless
an explicit base was provided. An explicitly named existing branch retains
its existing behavior. Uncommitted and untracked changes are not copied.
