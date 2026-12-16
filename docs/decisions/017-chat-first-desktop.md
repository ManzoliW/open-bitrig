# 017: Chat-first desktop

The desktop opens on a new conversation draft. A project can be selected from
the composer, or created locally as an empty Git repository; opening an
existing folder and cloning a public GitHub repository are available from the
native Project menu. The draft is carried into the chat and is not sent until
the user connects a provider and submits it.
Unsent drafts survive switching tabs but not an app restart.

The project sidebar and preview are closed on first use and their visibility
is remembered. Build configuration remains available from the toolbar and
the existing preview implementation remains independent of chat. The app
follows the system appearance until a theme is chosen.

On macOS the Tauri window uses native overlay title-bar controls and, where
supported, the operating system's Liquid Glass window effect. Only the title
bar exposes the material; content remains opaque for contrast. Older systems
fall back to a system material. Tauri's transparent WebView configuration
requires its `macos-private-api` feature, which can affect Mac App Store
distribution; this is a local desktop experiment, not a notarized release.

Claude Code runs in its unmodified interactive terminal, where its own login
and approval flow apply. Codex uses its app-server chat connection. A Claude
terminal launched from a chat uses the checkout captured by that chat.
