import { useEffect, useRef, useState, type FormEvent } from "react";
import { X } from "lucide-react";
import { Button } from "../../components/ui/button";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { Input } from "../../components/ui/input";
import { NativeSelect, NativeSelectOption } from "../../components/ui/native-select";
import type { ChatProvider } from "../../proto/ChatProvider";
import { errorText } from "../../lib/rpc";
import { THREAD_TAB, useWorkspace } from "../../shell/store";
import { providerNames } from "./providers";
import "../projects/project-dialog.css";

/** Makes a shared thread. It runs on the login of whoever makes it. */
export function NewThreadDialog({ onClose }: { onClose: () => void }) {
  const ws = useWorkspace();
  const dialog = useRef<HTMLDialogElement>(null);
  const [project, setProject] = useState(ws.projects[0]?.path ?? "");
  const [provider, setProvider] = useState<ChatProvider>("codex");
  const [title, setTitle] = useState("");
  const [model, setModel] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => { const element = dialog.current; element?.showModal(); return () => element?.close(); }, []);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (busy || !project) return;
    setBusy(true);
    setError("");
    try {
      const thread = await ws.client.call("chat.create", { project, provider, title: title.trim() || undefined, model: model.trim() || undefined });
      await ws.refreshThreads();
      ws.openTab(THREAD_TAB + thread.id);
      onClose();
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  };

  return (
    <dialog ref={dialog} className="project-dialog" aria-labelledby="new-thread-title" onCancel={(event) => { event.preventDefault(); if (!busy) onClose(); }}>
      <div className="project-dialog-header">
        <div>
          <h2 id="new-thread-title">New shared chat</h2>
          <p>Everyone with access to the project can join. The agent works in a new worktree on the hub and uses your sign-in.</p>
        </div>
        <IconTooltip label="Close" disabled={busy}><Button variant="ghost" size="icon-sm" type="button" onClick={onClose} disabled={busy} aria-label="Close"><X aria-hidden="true" /></Button></IconTooltip>
      </div>
      <form onSubmit={(event) => void submit(event)}>
        <label htmlFor="new-thread-project">Project</label>
        <NativeSelect id="new-thread-project" value={project} disabled={busy} onChange={(event) => setProject(event.target.value)}>
          {ws.projects.length === 0 && <NativeSelectOption value="">No projects on the hub</NativeSelectOption>}
          {ws.projects.map((item) => <NativeSelectOption key={item.path} value={item.path}>{item.name}</NativeSelectOption>)}
        </NativeSelect>
        <label htmlFor="new-thread-provider">Agent</label>
        <NativeSelect id="new-thread-provider" value={provider} disabled={busy} onChange={(event) => setProvider(event.target.value as ChatProvider)}>
          {(Object.keys(providerNames) as ChatProvider[]).map((id) => <NativeSelectOption key={id} value={id}>{providerNames[id]}</NativeSelectOption>)}
        </NativeSelect>
        <label htmlFor="new-thread-model">Model (optional)</label>
        <Input id="new-thread-model" autoComplete="off" spellCheck={false} value={model} disabled={busy} onChange={(event) => setModel(event.target.value)} placeholder="The agent's default" />
        <label htmlFor="new-thread-name">Title (optional)</label>
        <Input id="new-thread-name" autoComplete="off" value={title} disabled={busy} onChange={(event) => setTitle(event.target.value)} placeholder="Taken from the first message" />
        {error && <p className="project-dialog-error" role="alert">{error}</p>}
        <div className="project-dialog-actions">
          <Button variant="ghost" size="sm" type="button" onClick={onClose} disabled={busy}>Cancel</Button>
          <Button size="sm" type="submit" disabled={busy || !project}>{busy ? "Creating…" : "Create shared chat"}</Button>
        </div>
      </form>
    </dialog>
  );
}
