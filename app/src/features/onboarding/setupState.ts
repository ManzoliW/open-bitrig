import type { Provider } from "../providers/detection";
import { readFlag, WELCOME_DISMISSED } from "./steps";

export const steps = ["welcome", "mac", "agents", "complete"] as const;
export type Step = typeof steps[number];
export type Setup = { step: Step | "done" | "existing"; agent: Provider | null };
export const initialSetup: Setup = { step: "welcome", agent: null };
const key = "rig.macSetup.v1";

export function parseSetup(raw: string | null): Setup | null {
  try {
    const value = JSON.parse(raw ?? "null");
    if (!value || ![...steps, "done", "existing"].includes(value.step)) return null;
    const agent = value.agent === "codex" || value.agent === "claude" ? value.agent : null;
    return { step: value.step, agent };
  } catch {
    return null;
  }
}

// Remember only navigation and the explicit preference. Recheck the machine
// every time. Upgrades with projects or a dismissed legacy welcome opt out.
export function readSetup(): Setup | null {
  try {
    return parseSetup(localStorage.getItem(key));
  } catch {
    return null;
  }
}

export function firstLaunch(hasProjects: boolean): Setup {
  return hasProjects || readFlag(WELCOME_DISMISSED) ? { step: "existing", agent: null } : initialSetup;
}

export function saveSetup(state: Setup): boolean {
  try {
    localStorage.setItem(key, JSON.stringify(state));
    return true;
  } catch {
    return false;
  }
}
