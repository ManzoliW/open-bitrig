import { useState } from "react";
import { Button } from "../../components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "../../components/ui/dialog";
import { NativeSelect, NativeSelectOption } from "../../components/ui/native-select";
import { Input } from "../../components/ui/input";
import { joinPath, targetName } from "../../lib/targets";
import type { Project } from "../../proto/Project";
import { useWorkspace } from "../../shell/store";
import { BuildForm } from "../build/BuildForm";
import { isProjectRelativeFolder, loadSelection, saveSelection, type Selection } from "../toolbar/selection";
import "./project-settings.css";

/** Project-level actions; removing a project never deletes its files. */
export function ProjectSettings({ project, onClose, onAdvancedAgent }: { project: Project; onClose: () => void; onAdvancedAgent: () => void }) {
  const ws = useWorkspace();
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [actionFailed, setActionFailed] = useState(false);
  const [checkoutFailed, setCheckoutFailed] = useState(false);
  const [defaults, setDefaults] = useState(() => loadSelection(project.path));
  const [saveStatus, setSaveStatus] = useState<"" | "saved" | "failed">("");
  const [folderError, setFolderError] = useState(false);
  const updateDefaults = (patch: Partial<Selection>) => { setDefaults(old => ({ ...old, ...patch })); setSaveStatus(""); if ("folder" in patch) setFolderError(false); };
  const selectedFolder = project.selected_checkout ?? project.path;
  const startingFolders = [...new Set([project.path, selectedFolder, ...ws.agents.filter(agent => agent.repo === project.path).map(agent => agent.worktree)])];
  return <Dialog open onOpenChange={open => { if (!open && !removing) onClose(); }}>
    <DialogContent className="project-settings" aria-modal="true">
      <DialogHeader>
        <DialogTitle>Project settings</DialogTitle>
        <DialogDescription>Manage {project.name} and its build options.</DialogDescription>
      </DialogHeader>
      <div className="project-settings-content">
        <section className="project-settings-section">
          <h3>Project folder</h3>
          <p className="project-settings-path" title={project.path}>{project.path}</p>
          {project.selected_checkout && project.selected_checkout !== project.path && <><h3>Starting folder for new chats</h3><p className="project-settings-path" title={project.selected_checkout}>{project.selected_checkout}</p></>}
        </section>
        <details className="project-settings-section">
          <summary>Build defaults</summary>
          <p>These settings are remembered for this project and used by the toolbar.</p>
          <label className="project-settings-label" htmlFor="settings-build-folder">Folder inside project</label>
          <Input id="settings-build-folder" value={defaults.folder} onChange={event => updateDefaults({ folder: event.target.value })} placeholder="Project root" aria-invalid={folderError || undefined} aria-describedby={folderError ? "settings-folder-error" : undefined} />
          {folderError && <p id="settings-folder-error" role="alert">Enter a folder inside the project, such as app/ios. Absolute paths and . or .. are not allowed.</p>}
          <label className="project-settings-label" htmlFor="settings-build-scheme">Scheme or module</label>
          <Input id="settings-build-scheme" value={defaults.scheme} onChange={event => updateDefaults({ scheme: event.target.value })} placeholder="Automatic" />
          <label className="project-settings-label" htmlFor="settings-build-target">Run target</label>
          <NativeSelect id="settings-build-target" value={defaults.target} onChange={event => updateDefaults({ target: event.target.value })}>
            <NativeSelectOption value="">Automatic</NativeSelectOption>
            {defaults.target && !ws.targets.includes(defaults.target) && <NativeSelectOption value={defaults.target}>{targetName(defaults.target)} (unavailable)</NativeSelectOption>}
            {ws.targets.map(target => <NativeSelectOption key={target} value={target}>{targetName(target)}</NativeSelectOption>)}
          </NativeSelect>
          <label className="project-settings-label" htmlFor="settings-build-configuration">Configuration</label>
          <NativeSelect id="settings-build-configuration" value={defaults.configuration} onChange={event => updateDefaults({ configuration: event.target.value === "Release" ? "Release" : "Debug" })}>
            <NativeSelectOption value="Debug">Debug</NativeSelectOption><NativeSelectOption value="Release">Release</NativeSelectOption>
          </NativeSelect>
          <div className="project-settings-save"><Button type="button" size="sm" onClick={() => { if (!isProjectRelativeFolder(defaults.folder)) { setFolderError(true); setSaveStatus(""); return; } const saved = saveSelection(project.path, { ...defaults, folder: defaults.folder.trim() }); setSaveStatus(saved ? "saved" : "failed"); if (saved) window.dispatchEvent(new CustomEvent("rig:build-settings-changed", { detail: project.path })); }}>Save build defaults</Button><span role="status">{saveStatus === "saved" ? "Saved" : saveStatus === "failed" ? "Could not save settings on this device." : ""}</span></div>
        </details>
        <details className="project-settings-section">
          <summary>Build or run now</summary>
          <p>Choose options for this build or run.</p>
          <BuildForm targets={ws.targets} onBuild={async (folder, options) => { setActionFailed(false); const ok = await ws.build(joinPath(project.path, folder), options); setActionFailed(!ok); return ok; }} onRun={async (folder, options) => { setActionFailed(false); const ok = await ws.run(joinPath(project.path, folder), options); setActionFailed(!ok); return ok; }} onDone={onClose} />
          {actionFailed && <p role="alert" className="error">{ws.error ?? "Could not start this action. Please try again."}</p>}
        </details>
        <details className="project-settings-section">
          <summary>Advanced</summary>
          <label className="project-settings-label" htmlFor="project-start-folder">Starting folder for new chats</label>
          <NativeSelect id="project-start-folder" value={selectedFolder} disabled={ws.openingProject} onChange={event => { const path = event.target.value; setCheckoutFailed(false); void ws.openProject(path).then(result => setCheckoutFailed(!result)); }}>
            {startingFolders.map(path => <NativeSelectOption key={path} value={path}>{path === project.path ? "Original project folder" : path}</NativeSelectOption>)}
          </NativeSelect>
          {checkoutFailed && <p role="alert" className="error">Could not select this folder. Check that it is still available and try again.</p>}
          <p>New chats start from the last commit in this folder. Uncommitted changes are not copied.</p>
          <p>Start a separate agent or shell in a terminal.</p>
          <Button variant="outline" size="sm" type="button" onClick={onAdvancedAgent}>Open agent options</Button>
        </details>
        <section className="project-settings-section project-settings-remove">
          <h3>Remove project</h3>
          <p>Remove it from the project list without deleting files or closing chats. Reopen the project to use Files and Changes in those chats.</p>
          {confirmRemove ? <div className="project-settings-actions"><Button variant="ghost" size="sm" onClick={() => setConfirmRemove(false)} disabled={removing}>Cancel</Button><Button variant="destructive" size="sm" disabled={removing} onClick={() => { setRemoving(true); void ws.closeProject(project.path).finally(() => { setRemoving(false); onClose(); }); }}>{removing ? "Removing…" : "Remove from list"}</Button></div> : <Button variant="outline" size="sm" onClick={() => setConfirmRemove(true)}>Remove from list…</Button>}
        </section>
      </div>
    </DialogContent>
  </Dialog>;
}
