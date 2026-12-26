// Run targets, paths and small formatting helpers shared by the features.

import type { NodeInfo } from "../proto/NodeInfo";
import type { NodeListResult } from "../proto/NodeListResult";

/** Run targets, in the order rig-proto lists them, with names for people. */
export const TARGET_NAMES: [string, string][] = [
  ["ios-sim", "iOS Simulator"],
  ["android-emu", "Android emulator"],
  ["android-device", "Android device"],
];

/**
 * The toolbar's pseudo-target for an emulated iPhone Duo: an iOS run with
 * `device: "iphone-duo"` (docs/decisions/012-duo-emulation.md).
 */
export const DUO_TARGET = "iphone-duo";
export const DUO_TARGET_NAME = "iPhone Duo (emulated)";

/** What `run.start` gets for a toolbar target: the Duo is an iOS run with a device. */
export function runTarget(target: string): { target: string; device: string } {
  return target === DUO_TARGET ? { target: "ios-sim", device: DUO_TARGET } : { target, device: "" };
}

/** Whether `target` can be picked with these advertised targets. */
export function targetAvailable(target: string, targets: string[]): boolean {
  return target === DUO_TARGET ? targets.includes("ios-sim") : targets.includes(target);
}

/** The targets this machine and the connected nodes advertise. */
export function availableTargets(node: NodeInfo | null, nodes: NodeListResult | null): string[] {
  const all = new Set(node?.targets ?? []);
  for (const paired of nodes?.paired ?? []) {
    if (paired.link.state === "connected") paired.link.info.targets.forEach((t) => all.add(t));
  }
  return TARGET_NAMES.map(([target]) => target).filter((target) => all.has(target));
}

/**
 * The machines that can run `target` ("" for any target), this one first,
 * by the name `node` params take. rigd asks for one when several can.
 */
export function machinesFor(
  target: string,
  node: NodeInfo | null,
  nodes: NodeListResult | null,
): { name: string; label: string }[] {
  const fits = (targets: string[]) =>
    target === "" ? targets.length > 0 : targetAvailable(target, targets);
  const machines = node && fits(node.targets) ? [{ name: node.name, label: `${node.name} (this machine)` }] : [];
  for (const { name, link } of nodes?.paired ?? []) {
    if (link.state === "connected" && fits(link.info.targets)) machines.push({ name, label: name });
  }
  return machines;
}

export function targetName(target: string): string {
  if (target === DUO_TARGET) return DUO_TARGET_NAME;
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
