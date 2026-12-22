# 015: Structured Codex chat

Date: 2026-12-15

## Decisions

- A project's **New chat** opens a separate conversation without starting a
  terminal agent. On explicit connection, the local daemon starts the user's
  installed Codex CLI in app-server mode. The bridge is available only on the
  authenticated loopback daemon listener. Each chat owns a separate RPC
  connection and app-server process, so Codex requests cannot block the
  workspace's terminal connection.
- Account status and models come from the app-server. The UI does not invent
  a model list and locks the selected model once the thread starts. ChatGPT
  sign-in is an explicit action in the desktop app; the login URL is validated
  before the native browser is opened and is not shown in the interface.
  Existing Codex account settings may be used. API-key usage has its own
  billing. Authentication and a real provider response have not been verified
  by the credential-free fixtures.
- On the first message, rigd creates a new Git branch and worktree at the
  selected checkout's committed HEAD, then starts the Codex thread there.
  Uncommitted and untracked files are not copied. Only worktrees
  created by that chat connection are accepted; existing terminal agents do
  not share their worktrees with chat. The UI displays the branch and path.
  Worktrees and changes remain after the conversation ends.
- Conversation text is rendered from structured Codex output events, with
  thread and turn correlation. Stop requests interrupt a turn; the UI waits
  for the corresponding completion event. A disconnect ends the connection
  and requires reconnection. Conversations and worktree metadata are not
  restored in the UI after closing the tab or reloading: save the displayed
  worktree path to find the changes later.
- The macOS desktop keeps its daemon home private per launch. Its project
  list is saved on normal shutdown, but a crash or forced termination may
  leave it at the last saved version. If a connection closes while worktree
  creation is in flight, the worktree may be created without its path reaching
  the chat. These cases need persistent recovery in a later iteration.
- Threads request workspace-write sandboxing and on-request approvals. This
  first bridge declines approval requests and rejects other unsupported
  app-server requests; it does not offer an approval interface. Claude Code
  remains available through the existing terminal agent flow and is not a
  structured chat provider here. The simulator preview remains independent of
  the chat pane.
- Apple builds and simulator operations currently require a paired node even
  when the desktop is running on a Mac with Xcode. This private loopback setup
  does not pair one automatically; native local Xcode/Simctl routing is future
  work.

## Validation and limits

### Update: model controls and agent questions

The chat now offers reasoning levels reported by each Codex model and Plan
mode only when the installed app-server advertises it. Interactive questions
require an explicit user response; the protocol may use the same question
channel to request permission for an external app action, so the UI identifies
that possibility. Command and file approval requests are still declined.
Claude Code continues in its separate terminal. These capabilities depend on
the installed app-server version and have fixture coverage; they do not imply
that a real conversation or provider action was tested. Stop requires the
turn identifier returned by the app-server; if starting a turn times out
before its identifier is confirmed, interruption cannot be guaranteed.

The daemon bridge has a fake app-server fixture. The Playwright chat fixture
uses an in-memory RPC peer to exercise project chat, model selection, streamed
output, cancellation, multiple conversations, and failure handling without a
daemon, provider credentials, or paid agent. These tests do not establish
compatibility with a particular installed Codex version, successful browser
login, billing behavior, or a real coding session; those need separate
end-to-end verification.
