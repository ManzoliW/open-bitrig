/** True while a native or accessible modal is open. The command palette can
 * be excluded by its own shortcut handler, so its toggle still closes it. */
export function hasOpenModal(excludePalette = false): boolean {
  const selector = excludePalette
    ? 'dialog[open], [data-slot="dialog-content"][data-state="open"], [role="dialog"][aria-modal="true"]:not(.palette-shell)'
    : 'dialog[open], [data-slot="dialog-content"][data-state="open"], [role="dialog"][aria-modal="true"]';
  return document.querySelector(selector) !== null;
}
