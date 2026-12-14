// The palette's switch for desktop notifications about agents (remembered
// in localStorage). Turning them on also asks for permission if the
// browser has not been asked yet: the palette runs it from a key press or
// click, so the prompt is allowed.

import { Bell, BellOff } from "lucide-react";
import {
  currentPermission,
  notificationsEnabled,
  requestPermission,
  setNotificationsEnabled,
} from "../agents/desktopNotify";
import type { Command } from "./Palette";

export function notificationsCommand(): Command {
  const on = notificationsEnabled();
  return {
    id: "notifications",
    label: on ? "Turn off agent notifications" : "Turn on agent notifications",
    hint: "Settings",
    icon: on ? <BellOff size={14} /> : <Bell size={14} />,
    run: () => {
      setNotificationsEnabled(!on);
      if (!on && currentPermission() === "default") void requestPermission();
    },
  };
}
