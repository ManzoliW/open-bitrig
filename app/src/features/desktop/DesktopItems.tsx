// Desktop-app only: the status bar's update notice and the palette's
// update and start-at-login commands (docs/decisions/011-packaging.md).

import { isTauri } from "@tauri-apps/api/core";
import { Download, LogIn, RefreshCw } from "lucide-react";
import type { Command } from "../palette/Palette";
import {
  autostartEnabled,
  checkForUpdate,
  installUpdate,
  setAutostart,
  useUpdateState,
} from "./updates";

/** "Update available: Restart to update", or a check's result. */
export function UpdateNotice() {
  const update = useUpdateState();
  switch (update.kind) {
    case "idle":
      return null;
    case "checking":
      return <span className="status-item muted">Checking for updates…</span>;
    case "available":
      return (
        <button
          type="button"
          className="status-item status-btn"
          title={`Install rig ${update.version} and restart the app. Agents keep running in rigd.`}
          onClick={() => void installUpdate()}
        >
          <Download size={12} aria-hidden="true" />
          Update available: <span className="status-link">Restart to update</span>
        </button>
      );
    case "installing":
      return <span className="status-item muted">Installing rig {update.version}…</span>;
    case "message":
      return (
        <span className={`status-item ${update.error ? "error" : "muted"}`} title={update.text}>
          {update.text}
        </span>
      );
  }
}

/** Palette commands that only make sense in the desktop app. */
export function desktopCommands(): Command[] {
  if (!isTauri()) return [];
  const list: Command[] = [
    {
      id: "check-updates",
      label: "Check for updates",
      hint: "App",
      icon: <RefreshCw size={14} />,
      run: () => void checkForUpdate(false),
    },
  ];
  const login = autostartEnabled();
  // macOS does not enable a login item; still allow removing a previous one.
  const isMac = /Mac/i.test(navigator.platform);
  if (login !== null && (login || !isMac))
    list.push({
      id: "autostart",
      label: login ? "Don't open rig at login" : "Open rig at login",
      hint: "Settings",
      icon: <LogIn size={14} />,
      run: () => void setAutostart(!login),
    });
  return list;
}
