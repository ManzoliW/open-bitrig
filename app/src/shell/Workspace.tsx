// The workspace layout:
//
//   ┌ Toolbar ──────────────────────────────────────────┐
//   ├ Sidebar │ Tabs (agents, builds)     │ Preview      ┤
//   │         ├ BottomDrawer ─────────────┤              │
//   └ StatusBar ────────────────────────────────────────┘
//
// Each region is one feature folder under src/features. This file only
// arranges them.

import { useEffect } from "react";
import type { RigClient } from "../lib/rpc";
import { Splitter, usePaneSize } from "../ui/Splitter";
import { Toolbar } from "../features/toolbar/Toolbar";
import { Sidebar } from "../features/sidebar/Sidebar";
import { PreviewPane } from "../features/preview/PreviewPane";
import { BottomDrawer } from "../features/drawer/BottomDrawer";
import { StatusBar } from "../features/statusbar/StatusBar";
import { Welcome } from "../features/onboarding/Welcome";
import { WorkspaceProvider, useWorkspace } from "./store";
import { Tabs } from "./Tabs";
import { preloadWhenIdle } from "./lazy";

export function Workspace({ client }: { client: RigClient }) {
  return (
    <WorkspaceProvider client={client}>
      <Layout />
    </WorkspaceProvider>
  );
}

function Layout() {
  const ws = useWorkspace();
  useEffect(preloadWhenIdle, []);
  const [sidebar, setSidebar] = usePaneSize({ id: "sidebar", initial: 260, min: 180, max: 480 });
  const [preview, setPreview] = usePaneSize({ id: "preview", initial: 340, min: 220, max: 720 });
  return (
    <div className="workspace">
      <Toolbar />
      <div className="workspace-body">
        <div className="pane" style={{ width: sidebar }}>
          <Sidebar />
        </div>
        <Splitter axis="x" side={-1} size={sidebar} onSize={setSidebar} label="Resize the sidebar" />
        <main className="main">
          {ws.error && (
            <div className="banner error" role="alert">
              <span>{ws.error}</span>
              <button className="link" onClick={ws.clearError}>
                Dismiss
              </button>
            </div>
          )}
          <Welcome />
          <Tabs />
          <BottomDrawer />
        </main>
        <Splitter axis="x" side={1} size={preview} onSize={setPreview} label="Resize the preview" />
        <div className="pane" style={{ width: preview }}>
          <PreviewPane />
        </div>
      </div>
      <StatusBar />
    </div>
  );
}
