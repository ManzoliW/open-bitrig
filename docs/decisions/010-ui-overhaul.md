# 010: UI overhaul (workspace layout and features)

Date: 2026-12-14 · After M7 (0.1.0-rc.5)

## Why

The first UI proved the protocol but not the product: a sidebar of forms,
an empty centre, the simulator buried inside a run's tab, and paths typed
by hand. Bitrig (chat beside a live app preview) and Orca (projects →
worktrees → agents, status and diffs) set the bar testers compare us to.

## Decisions

- **Layout.** Toolbar on top (project, scheme, device, Run/Stop), then
  sidebar | tabs (agents, builds) with a bottom drawer | preview pane, and
  a status bar for this machine and the paired nodes. `src/shell/Workspace.tsx`
  arranges the regions and nothing else.
- **One folder per feature** under `app/src/features/` (toolbar, sidebar,
  agents, build, drawer, preview, statusbar, palette, onboarding), each with
  its own components and CSS. Shared state and rigd calls live in
  `src/shell/store.tsx` (`useWorkspace()`); features add to it in small,
  separate blocks so parallel branches merge cleanly.
- **The run's screen lives in the preview pane**, always visible, not inside
  the run's tab. The pane shows the newest run with a simulator, live while
  it runs.
- **Lightest dependencies.** Added: `lucide-react` (icons; only the icons
  used are bundled). Rejected:
  - `react-resizable-panels` 4.x: grids, tab workspaces and drag-and-drop in
    a 268 KB bundle; `src/ui/Splitter.tsx` (≈90 lines, pointer + keyboard,
    sizes remembered in localStorage) covers our three dividers.
  - Radix / shadcn, cmdk, Tailwind: small own components and CSS variables
    are enough for a single-window app; revisit if menus or dialogs grow
    complex enough to need focus-trapping libraries.
  - [RustJX](https://github.com/rustjx/rustjx) (server-rendered React in
    Rust): rig's UI is a client app loaded from loopback inside Tauri, so
    SSR buys nothing, and V8 in `rigd` would cost tens of MB and a native
    download at build time.
- **Design tokens** in `src/styles.css` `:root`: colours, radii, spacing,
  sizes, monospace font. Dark by default, light when the OS asks (or
  `data-theme="light"` on `<html>`). Features use variables, never raw
  colours.
- **E2E in worktrees.** `RIGD_BIN` lets `app/e2e` use a `rigd` built in
  another checkout, so a UI-only worktree need not build the daemon.

## Work split (Phase 1)

Each stream owns its folders; `store.tsx`, `Tabs.tsx`, `styles.css` (tokens)
and `e2e/agents.spec.ts` are shared and edited minimally.

| Stream | Owns | Delivers |
| --- | --- | --- |
| A Toolbar | `features/toolbar`, `features/palette` | project / scheme / target pickers, Run, Build, Stop, Ctrl+K palette, shortcuts |
| B Preview | `features/preview` | device frame, live status, screenshot, fit and zoom, empty state with Run |
| C Build output | `features/build`, `features/drawer` | Issues list, build and app log drawer, progress in the tab |
| D Onboarding | `features/sidebar`, `features/onboarding`, `features/statusbar`, `src-tauri` | folder picker, first-run steps, pairing from the UI, node details |
| E Agents | `features/agents`, `crates/*` (one new method) | new-agent dialog, status badges, worktree diff review |
