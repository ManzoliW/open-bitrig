# 017: Chat-first desktop

The desktop opens on a new conversation draft. The composer defaults to a new
project, or can target an existing project selected from the same control.
Continuing with a new project asks for its name and destination before
creating an empty Git repository. Opening an existing folder and cloning a
public GitHub repository are available from the native Project menu. The draft
is carried into the chat and is not sent until
the user connects a provider and submits it.
Unsent drafts survive switching tabs but not an app restart.

The project sidebar and preview are closed on first use and their visibility
is remembered. Build configuration remains available from the toolbar and
the existing preview implementation remains independent of chat. The app
follows the system appearance until a theme is chosen.

The right panel provides a Preview tab and reserves disabled Files and Changes
tabs for future work; it does not yet implement a file browser or Git diff
view there (built since: decision 023 for Files). Hiding the panel preserves
the preview and its live stream.
Interface chrome is not selectable as document text, while editable fields,
conversation content and diagnostic output remain selectable and copyable.

Default workspace shortcuts are defined together in `shortcuts.ts`: Cmd/Ctrl+N
starts a new chat, Cmd/Ctrl+B toggles the sidebar, and Cmd/Ctrl+Shift+B builds.
The palette keeps Cmd/Ctrl+K. The web shortcut handler leaves terminal keys
alone except for the palette and macOS Cmd+B; terminal Ctrl+B remains available.
The desktop's native New Chat menu accelerator remains available.
User-customizable bindings are not implemented yet.

On macOS the Tauri window uses native overlay title-bar controls and, where
supported, the operating system's Liquid Glass window effect. Only the title
bar exposes the material; content remains opaque for contrast. Older systems
fall back to a system material. Tauri's transparent WebView configuration
requires its `macos-private-api` feature, which can affect Mac App Store
distribution; this is a local desktop experiment, not a notarized release.

Claude Code runs in its unmodified interactive terminal, where its own login
and approval flow apply. Codex uses its app-server chat connection. A Claude
terminal launched from a chat uses the checkout captured by that chat.
