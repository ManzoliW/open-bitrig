# 021: rigd starts at login

Date: 2026-12-24 · `rig service install | uninstall | restart | status`

## Goal

A build node, or a computer without the desktop app, has `rigd` after a
restart without anyone opening a terminal. No administrator rights, no
system-wide service, never two daemons on one port.

## Decisions

### One command, each system's own mechanism

| | Registered as | Starts rigd again |
| --- | --- | --- |
| macOS | LaunchAgent `~/Library/LaunchAgents/dev.rig.rigd.plist`, in `gui/<uid>` | after a failure, 10 s later |
| Linux | systemd user unit `~/.config/systemd/user/rigd.service` | after a failure, 10 s later |
| Windows | value `rigd` in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` | after a failure, 10 s later (rig's launcher) |

A rigd that ends well (it was asked to stop) stays stopped until the next
login. rigd now treats SIGTERM, which launchd and systemd send, like Ctrl-C:
it stops its agents and exits with 0.

The descriptions are plain functions in `rig_core::service`, compiled and
tested on every OS; the calls to `launchctl`, `systemctl` and `reg` are in
`crates/rig-cli/src/service.rs` behind a trait the tests replace.

- **macOS.** `ProcessType` is `Interactive`, because launchd slows down the
  others and builds run inside this one. `--keep-awake` runs rigd under
  `/usr/bin/caffeinate -i`. caffeinate becomes rigd (`exec`), so launchd
  sees rigd's own process and exit status. It is off by default: a laptop
  you code on should sleep.
- **Linux.** Without a systemd user session (containers, WSL without
  systemd, other init systems), `install` writes nothing, says so and prints
  the command to put in the desktop's own startup settings. `--at-boot` runs
  `loginctl enable-linger`; without it, `install` only mentions that. (A server
  gets a system service instead: decision 029.) systemd refuses a program whose
  path has a quote or a backslash, however it is escaped, so `install` does
  too; `--rigd` can name a link elsewhere.
- **Windows.** A task at logon can need administrator rights and shows a
  console; a service needs them always. The Run key needs none, but gives a
  console program a window, cannot restart it, and takes 260 characters. So
  it starts **`rig-login.exe`**, a small program without a window that ships
  with `rig`. It reads `service.json` beside it and starts rigd with
  `CREATE_NO_WINDOW`, as the desktop app does (decision 011), so git and
  agents show no windows either. Not taken: `conhost.exe --headless`, which
  is undocumented and a pattern antivirus programs look for.
  - Both run from copies in `%LOCALAPPDATA%\rig-service`, so an installer
    can replace `rig.exe` and `rigd.exe` while the service runs. The
    launcher refreshes its `rigd.exe` from the installed one at each start.
  - `running.lock`, held open without sharing, shows that a launcher runs. A
    file named `stop` asks it to end rigd and leave; no process ids, which
    could belong to something else by then. This ends rigd abruptly.

### Two daemons never fight for the port

The service runs `rigd --service`. While something else answers on the port
it **waits**, logs that once, and takes over when the port is free. Failing
would make the system start it again every 10 s. This covers:

- a rigd the user started by hand: `install` never stops it. It registers
  the service, does not start it, and says how to switch over;
- the desktop app on Windows and Linux, opening at login at the same moment.
  Whichever rigd gets the port, the app uses it: its own rigd exits when it
  loses, and the app already looks once more then (decision 011). If the
  app's wins, the service waits. Both use the same rig home and token.
  `rig service restart` then says that another rigd has the port;
- the desktop app on macOS runs a private rigd on its own port and never
  meets this one.

"Open rig at login" in the app is separate (it uses the name `rig`, this
`rigd`) and safe to have on as well.

### The environment

Login programs get a minimal `PATH`, so agents, git and the Android SDK
would not be found.

- **macOS and Linux:** `install` copies the terminal's `PATH` into the
  service (without repeated and relative entries, and with the system's
  folders added), with `ANDROID_HOME`, `ANDROID_SDK_ROOT`,
  `ANDROID_USER_HOME`, `ANDROID_AVD_HOME`, `ANDROID_ADB_SERVER_PORT`,
  `JAVA_HOME`, `GRADLE_USER_HOME`, `DEVELOPER_DIR`, `CLAUDE_CONFIG_DIR`,
  `CODEX_HOME`, `LANG`, `LC_ALL`, `LC_CTYPE` and `RIG_LOGCAT_ALL` when set.
  After changing one, run `install` again, then `restart`. Not taken: a
  login shell at each start, as the app does. It misses what is only in
  `.zshrc` or `.bashrc`, and a broken profile would stop rigd unseen.
- **Windows:** nothing is copied. Login programs get the user's whole
  environment from the registry; a copy would go stale. Variables set only
  in a PowerShell profile are missing: set them for the user instead.
- **No secrets by themselves.** API keys and proxies are not copied;
  `--env NAME` adds one, stored unencrypted. The file is readable only by
  the user (0600).
- `RIG_HOME` is always written, and `--config` when given, both absolute.

### Files, upgrades and moves

- rigd writes its own log, `<rig home>/logs/rigd-service.log`, moved to
  `.log.1` at 10 MB, so at most two are kept. launchd's `StandardOutPath`
  has no limit. Panics and a bad config go in too. It is not the app's
  `rigd.log`: each file has one writer.
- `install` is safe to repeat. It never restarts a running service, which
  would end agents: it says when `restart` is needed.
- It picks the rigd next to `rig`, or a link on `PATH` to that same file,
  which survives a package manager's upgrade, and refuses one of another
  version. If the program moves, `status` says so and `install` mends it
  (on Windows the last copy keeps working meanwhile).
- Every file rig writes says so. `install` and `uninstall` refuse to touch a
  file or Run value of the same name that rig did not make. Logs, settings
  and pairing stay. macOS keeps an "enabled" note for the label.

## Limits

- It starts at **login**, not at boot. A Mac build node must log in after a
  restart (with FileVault, someone types the password); simulators need the
  logged-in session anyway.
- On macOS, a rigd started by launchd does not have your terminal's
  permissions. macOS may ask again for incoming connections, the local
  network, and for projects in Documents, Desktop or Downloads.
- On Linux the service may start before the desktop session, without
  `DISPLAY` or your ssh agent.
- `rig service status` cannot tell whether a running service has the port or
  waits for it; it points to the log, which does.
- rigd ends cleanly with clients connected, but a connection stuck half-way
  through an HTTP request holds it up until launchd or systemd kill it.
- One service per user: installing with another `RIG_HOME` replaces it.
- Ending `rigd` in the Task Manager is a failure, so it comes back; use
  `rig service uninstall`.
- `rig-login` is in the macOS and Linux archives too, where it only says
  that it is for Windows. dist's `binaries` setting may leave it out;
  unverified, so not used.

## Testing

Automatic: the three formats with spaces, quotes, `&`, `%`, `$`, backslashes
and non-ASCII characters, read back by rig and (the plist, on macOS) by
`plutil`; every command against a fake system for the three OSes; the
launcher's restart and stop logic; and real `rigd --service` processes with
a temporary rig home: waiting for the port, taking over, SIGTERM, a bad
config.

**Never run: a real installed service, on any OS.** It was written on a Mac
whose rigd serves another computer. The Windows-only lines (the hidden
console, the lock, the launcher without a window) were type-checked for
Windows there, never run. Before a release, by hand:

**All**

1. No rigd running: `rig service install`, then `rig status` answers and
   `rig service status` says `running`. Run `install` again: "nothing
   changed", and `rig status` shows the uptime going on.
2. Log out and in: `rig status` answers, with no window or terminal opened.
3. `rig agent new --cmd claude` (and `rig run` of the Android example)
   works in it, as from a terminal.
4. Kill rigd by force: it is back within about 15 s.
5. `rig service uninstall`, then start `rigd` by hand with an agent in it.
   `rig service install` leaves it alone and says so. Log in again with a
   rigd holding the port: `rigd-service.log` says it waits; stop the other,
   and it takes over.
6. Upgrade both programs while the service runs, then `rig service restart`:
   `rig status` shows the new version.
7. `rig service uninstall`: rigd stops, nothing is left (below), and it does
   not start at the next login.

**macOS**

- `launchctl print gui/$(id -u)/dev.rig.rigd` while running; nothing after
  uninstalling. The "Background Items Added" notice names rigd.
- Switch rigd off in System Settings › General › Login Items: `status`
  says so, and `install` turns it on.
- `--keep-awake`: `pmset -g assertions` lists caffeinate; it goes when rigd
  stops.
- Install over SSH, with and without someone logged in on the screen.
- From a paired PC, build and run a project; allow what macOS asks for.

**Linux**

- `systemctl --user status rigd` and `systemd-analyze --user verify
  ~/.config/systemd/user/rigd.service`, also with a home path with a space.
- In a container without systemd: the message, and no file written.
- With linger on: rigd runs after a reboot before anyone logs in.

**Windows 10 and 11, with a user name with a space and an accent**

- No console window or flash at login, on `install`, or when an agent runs
  git. No administrator prompt. SmartScreen and Defender say nothing.
- Task Manager › Startup apps lists `rig-login`; switched off there it does
  not start (`rig service status` does not notice).
- `rig service install | Out-String` returns at once.
- With "Open rig at login" also on: one rigd answers, and the app connects.
- After uninstalling, `%LOCALAPPDATA%\rig-service` and the Run value are
  gone.
