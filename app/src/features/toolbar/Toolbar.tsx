// The top bar. Phase 0: brand only; the project / scheme / device pickers
// and Run / Stop come next (see docs/decisions/010-ui-overhaul.md).

export function Toolbar() {
  return (
    <header className="toolbar">
      <span className="brand">rig</span>
      <span className="spacer" />
    </header>
  );
}
