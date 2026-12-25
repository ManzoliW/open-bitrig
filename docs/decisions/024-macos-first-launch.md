# 024 — First launch on macOS

## Entry and persistence

After the Tauri connection, `SetupGate` uses the first workspace snapshot
to distinguish an upgrade from an empty profile. A user with projects or a
dismissed legacy welcome goes straight to Home. That decision is remembered
even if all projects are later removed. If the snapshot stalls for five seconds,
offer setup without assuming consent to start a provider. Browser, Windows
and Linux clients keep their existing startup flows.

The WebView stores only the step and optional agent choice in
`rig.macSetup.v1`. The existing theme and notification preferences keep
their own keys. An interrupted first run resumes with fresh checks. Invalid
progress falls back to the initial decision. Blocked storage limits changes
to the session. **Set up later** finishes without an agent. **Settings →
Reopen setup** overlays the mounted workspace, preserving tabs and drafts.
Cancel discards the draft agent choice. Appearance changes apply immediately.
Reconfiguration only replaces the saved setup when **Open workspace** is
pressed. No part of setup edits the daemon's project list.

## Checks and actions

- The authenticated local `provider.detect` RPC follows the existing launcher
  precedence. It returns executable presence plus optional numeric version
  hints from recognized native Codex standalone and Claude release paths.
  Other layouts show an unknown version. A renamed or stale binary can be
  misleading. No executable, configuration, keychain or account is queried
  for a version. The RPC returns a timeout after four seconds. A filesystem
  operation on a blocked volume can outlive the response.
- The macOS shell checks metadata for Git in standard locations on the
  app's PATH. The Apple shim alone is insufficient. Git is needed for project
  checkouts and branches. Xcode is optional on the workstation and needed
  on the paired Apple build node. Detection checks the standard Xcode and
  Xcode-beta app bundles. It does not confirm the selected toolchain,
  license, simulator runtimes or a working build. No Apple tools run.
- Tool and agent checks are independent. Each UI check expires after six
  seconds. Refocusing the window or using **Check again** refreshes results.
  Detection cannot verify sign-in, supported models or billing.
- The shell accepts fixed guide IDs for [Codex](https://developers.openai.com/codex/cli/),
  [Claude Code](https://code.claude.com/docs/en/setup),
  [Git](https://git-scm.com/install/mac) and [Xcode](https://developer.apple.com/xcode/).
  Installation remains with the user and vendor. The app accepts no install
  command, arbitrary URL, password or API key during setup.
- First-run profiles connect explicitly. **Connect Codex** loads account
  models. Sign-in is available inside a project chat. Claude Code uses the
  existing terminal confirmation and its own login. Existing profiles retain
  their previous Home model preload until they finish setup themselves.

## Permissions

**Review** opens a fixed System Settings destination. Files & Folders applies
when opening a protected project location. Local Network applies when
contacting a build Mac on the LAN. The network link opens Privacy & Security,
where the user can choose Local Network. Notifications are optional for agent
attention. The app switch only controls whether OpenBitRig sends alerts.
The [Tauri notification plugin on desktop](https://docs.rs/tauri-plugin-notification/2.8.1/src/tauri_plugin_notification/desktop.rs.html#197-207)
always reports granted, so the setup UI makes no claim about macOS authorization.

The OS may list an app only after first use. Check access by retrying the
actual action after returning. Setup never probes protected directories,
pairs a machine, sends a test notification, requests Full Disk Access or
changes a system permission. Pane routing can vary by macOS release.

## Verification

1. From the root, run `cargo test --locked`, `cargo fmt --all -- --check`
   and `cargo clippy --all-targets -- -D warnings`. Repeat from
   `app/src-tauri` for the separate desktop workspace.
2. In `app`, run `npm ci`, `npm test`, `npm run build` and
   `npm run e2e -- first-launch.spec.ts home-fixture.spec.ts`.
   The Playwright cases use the React entry point with test-only RPC and
   Tauri peers. They exercise refusal, delayed and unavailable results, zero,
   one and two agents, rechecks, reconfiguration, persistence and keyboard
   navigation. They do not change OS permissions.
3. For a native review, build a separate identity from `app`. Pick a fresh
   identifier for another clean profile. Never clear the normal app's data.

   ```sh
   npm run tauri -- build --debug --bundles app --config '{"identifier":"dev.rig.setup.review","productName":"OpenBitRig Review"}'
   ```

4. Open the bundle under `src-tauri/target/debug/bundle/macos`. Try System,
   Light and Dark at 1200×780 and 720×480. Tab through controls, use arrows
   in each group and Escape to go back. Quit midway and reopen. Finish with
   no agent or one installed agent. Verify the Home selection, then reopen
   setup from Settings with an unsent draft and cancel.
5. On an authorized test machine, separately validate the System Settings
   destinations and retry a previously denied operation. Live installs,
   notification delivery, account sign-in and actual builds require separate
   verification.
