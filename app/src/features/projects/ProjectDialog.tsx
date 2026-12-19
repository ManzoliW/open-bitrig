import { useEffect, useRef, useState, type FormEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { X } from "lucide-react";
import { Button } from "../../components/ui/button";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { Input } from "../../components/ui/input";
import { pickFolder } from "../sidebar/folders";
import "./project-dialog.css";

export function ProjectDialog({ mode, onClose, onCreated }: {
  mode: "create" | "clone";
  onClose: () => void;
  onCreated: (path: string) => void | Promise<void>;
}) {
  const [value, setValue] = useState("");
  const [parent, setParent] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const dialog = useRef<HTMLDialogElement>(null);
  const creating = mode === "create";
  useEffect(() => { const element = dialog.current; element?.showModal(); return () => element?.close(); }, []);

  async function chooseFolder() {
    try {
      const selected = await pickFolder("Choose destination folder");
      if (selected) setParent(selected);
    } catch {
      setError("Could not open the folder picker.");
    }
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (busy || !value.trim() || !parent) return;
    setBusy(true);
    setError("");
    try {
      const path = creating
        ? await invoke<string>("create_project", { name: value.trim(), parent })
        : await invoke<string>("clone_github", { url: value.trim(), parent });
      await onCreated(path);
      onClose();
    } catch (e) {
      setError(typeof e === "string" ? e : e instanceof Error ? e.message : "Could not complete this action. Please try again.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <dialog ref={dialog} className="project-dialog" aria-labelledby="project-dialog-title" onCancel={(e) => { e.preventDefault(); if (!busy) onClose(); }}>
        <div className="project-dialog-header">
          <div>
            <h2 id="project-dialog-title">{creating ? "New project" : "Clone from GitHub"}</h2>
            <p>{creating ? "Start with an empty Git project and a new chat." : "Clone a public GitHub repository. Private repositories are not supported yet."}</p>
          </div>
          <IconTooltip label="Close" disabled={busy}><Button variant="ghost" size="icon-sm" type="button" onClick={onClose} disabled={busy} aria-label="Close"><X aria-hidden="true" /></Button></IconTooltip>
        </div>
        <form onSubmit={(e) => void submit(e)}>
          <label htmlFor="project-dialog-value">{creating ? "Project name" : "GitHub repository URL"}</label>
          <Input id="project-dialog-value" autoFocus autoComplete="off" value={value} onChange={(e) => setValue(e.target.value)} placeholder={creating ? "My project" : "https://github.com/owner/repository"} disabled={busy} />
          <span className="project-dialog-label">Destination</span>
          <div className="project-dialog-destination">
            <span title={parent}>{parent || "Choose a folder"}</span>
            <Button variant="outline" size="sm" type="button" onClick={() => void chooseFolder()} disabled={busy} aria-label="Choose destination folder">Choose…</Button>
          </div>
          {error && <p className="project-dialog-error" role="alert">{error}</p>}
          <div className="project-dialog-actions">
            <Button variant="ghost" size="sm" type="button" onClick={onClose} disabled={busy}>Cancel</Button>
            <Button size="sm" type="submit" disabled={busy || !value.trim() || !parent}>{busy ? (creating ? "Creating…" : "Cloning…") : (creating ? "Create project" : "Clone repository")}</Button>
          </div>
        </form>
    </dialog>
  );
}
