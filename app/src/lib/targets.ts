// Run targets, paths and small formatting helpers shared by the features.

import type { NodeInfo } from "../proto/NodeInfo";
import type { NodeListResult } from "../proto/NodeListResult";

/** Run targets, in the order rig-proto lists them, with names for people. */
export const TARGET_NAMES: [string, string][] = [
  ["ios-sim", "iOS Simulator (Mac)"],
  ["android-emu", "Android emulator (this machine)"],
  ["android-device", "Android device (this machine)"],
];

/** The targets this machine and the connected nodes advertise. */
export function availableTargets(node: NodeInfo | null, nodes: NodeListResult | null): string[] {
  const all = new Set(node?.targets ?? []);
  for (const paired of nodes?.paired ?? []) {
    if (paired.link.state === "connected") paired.link.info.targets.forEach((t) => all.add(t));
  }
  return TARGET_NAMES.map(([target]) => target).filter((target) => all.has(target));
}

export function targetName(target: string): string {
  return TARGET_NAMES.find(([t]) => t === target)?.[1] ?? target;
}

/** `folder` (relative, `/` separators) inside `root`, in the root's style. */
export function joinPath(root: string, folder: string): string {
  const parts = folder.split(/[\\/]+/).filter(Boolean);
  if (parts.length === 0) return root;
  const sep = root.includes("\\") && !root.includes("/") ? "\\" : "/";
  return [root.replace(/[\\/]+$/, ""), ...parts].join(sep);
}

export function formatUptime(ms: number): string {
  const s = Math.floor(ms / 1000);
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  if (h < 24) return `${h}h ${m % 60}m`;
  return `${Math.floor(h / 24)}d ${h % 24}h`;
}
