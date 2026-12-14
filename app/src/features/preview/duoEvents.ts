// "Fold / Unfold iPhone Duo" from outside the preview (the palette and the
// shortcut live in the toolbar). Small on purpose: the Duo preview itself
// is loaded on demand.

const FOLD_EVENT = "rig:duo-fold";

/** Asks the Duo preview, if one is showing, to fold or unfold. */
export function requestFold() {
  window.dispatchEvent(new CustomEvent(FOLD_EVENT));
}

/** Calls `fold` on each request; returns the unsubscribe. */
export function onFoldRequest(fold: () => void): () => void {
  window.addEventListener(FOLD_EVENT, fold);
  return () => window.removeEventListener(FOLD_EVENT, fold);
}
