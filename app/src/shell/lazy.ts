// Parts of the UI that are not on screen at first paint, loaded on demand so
// the connection screen and the workspace shell come up without them
// (docs/decisions/010-ui-overhaul.md » Bundle size). Each loader is the one
// `import()` for its module, so a preload and the React.lazy share a fetch.
//
// Keep these modules out of every static import, or the bundler folds them
// back into the main chunk.

import { lazy } from "react";

const loadAgentTerminal = () => import("../features/agents/AgentTerminal");
const loadChangesView = () => import("../features/agents/ChangesView");
const loadNewAgentDialog = () => import("../features/agents/NewAgentDialog");
const loadPalette = () => import("../features/palette/Palette");
const loadPairDialog = () => import("../features/onboarding/PairDialog");
const loadDuoPreview = () => import("../features/preview/DuoPreview");
const loadSharedThread = () => import("../features/chat/SharedThread");

/** xterm.js, its addons and its CSS. */
export const AgentTerminal = lazy(() => loadAgentTerminal().then((m) => ({ default: m.AgentTerminal })));
/** The agent diff and the ship bar. */
export const ChangesView = lazy(() => loadChangesView().then((m) => ({ default: m.ChangesView })));
export const NewAgentDialog = lazy(() => loadNewAgentDialog().then((m) => ({ default: m.NewAgentDialog })));
export const Palette = lazy(() => loadPalette().then((m) => ({ default: m.Palette })));
export const PairDialog = lazy(() => loadPairDialog().then((m) => ({ default: m.PairDialog })));
/** The emulated iPhone Duo: two screens in a foldable frame (decision 012). Only for Duo runs. */
export const DuoPreview = lazy(() => loadDuoPreview().then((m) => ({ default: m.DuoPreview })));
/** A hub's shared thread (decision 025). */
export const SharedThread = lazy(() => loadSharedThread().then((m) => ({ default: m.SharedThread })));

/** A member's own sign-ins to the hub's agents (decision 027). */
export const ChatLoginDialog = lazy(() => import("../features/chat/ChatLoginDialog").then((m) => ({ default: m.ChatLoginDialog })));

/** Members and machines of the organization (decision 025). */
export const OrgDialog = lazy(() => import("../features/org/OrgDialog"));

/**
 * Fetch the likely-next chunks once the browser is idle, so the first
 * terminal, Ctrl+K or "+ Agent" opens without waiting on the network.
 * Returns a cancel function for an effect cleanup.
 */
export function preloadWhenIdle(): () => void {
  const loaders = [loadAgentTerminal, loadPalette, loadNewAgentDialog, loadChangesView, loadPairDialog];
  const run = () => {
    for (const load of loaders) load().catch(() => {});
  };
  // WebKit (Tauri on macOS) has no requestIdleCallback.
  if (typeof requestIdleCallback === "function") {
    const handle = requestIdleCallback(run, { timeout: 3000 });
    return () => cancelIdleCallback(handle);
  }
  const handle = setTimeout(run, 1000);
  return () => clearTimeout(handle);
}
