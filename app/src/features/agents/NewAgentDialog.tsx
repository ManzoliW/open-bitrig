// The new-agent dialog: pick a preset (Claude Code, Codex, a shell) or
// type a command, and start it in its own worktree of a project.
// The project settings advanced action loads it on first use.

import { useEffect, useRef, useState } from "react";
import type { FormEvent } from "react";
import { Bot, Sparkles, SquareTerminal, X, type LucideIcon } from "lucide-react";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { useWorkspace } from "../../shell/store";
import { programName, splitArgs } from "./diff";
import "./agents.css";

type Preset = { name: string; icon: LucideIcon; cmd: string; args: string };

/** The user's shell: cmd on Windows; elsewhere their login shell from $SHELL. */
function shellPreset(os: string | undefined): Preset {
  const windows = os ? os === "windows" : navigator.userAgent.includes("Windows");
  return windows
    ? { name: "Shell", icon: SquareTerminal, cmd: "cmd", args: "" }
    : { name: "Shell", icon: SquareTerminal, cmd: "sh", args: `-c 'exec "\${SHELL:-sh}" -l'` };
}

function presets(os: string | undefined): Preset[] {
  return [
    { name: "Claude Code", icon: Sparkles, cmd: "claude", args: "" },
    { name: "Codex", icon: Bot, cmd: "codex", args: "" },
    shellPreset(os),
  ];
}

export function NewAgentDialog({ repo, onClose, initialProvider = "claude", initialCheckout, initialClaudeModel, initialPrompt }: { repo: string; onClose: () => void; initialProvider?: "claude" | "codex"; initialCheckout?: string; initialClaudeModel?: string; initialPrompt?: string }) {
  const ws = useWorkspace();
  const dialog = useRef<HTMLDialogElement>(null);
  const choices = presets(ws.node?.os);
  const selected = choices.find((choice) => choice.cmd === initialProvider) ?? choices[0];
  const [cmd, setCmd] = useState(selected.cmd);
  const [args, setArgs] = useState(selected.args);
  const [claudeModel, setClaudeModel] = useState(
    initialClaudeModel && ["sonnet", "opus", "haiku"].includes(initialClaudeModel) ? initialClaudeModel : "",
  );
  const [branch, setBranch] = useState("");
  const [project, setProject] = useState(repo);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const [copyStatus, setCopyStatus] = useState<"idle" | "copied" | "failed">("idle");

  useEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!cmd.trim() || busy) return;
    setBusy(true);
    setFailed(false);
    const agent = await ws.spawnAgent({
      cmd: cmd.trim(),
      args: [...splitArgs(args), ...(cmd.trim() === "claude" && claudeModel ? ["--model", claudeModel] : [])],
      repo: project,
      checkout: project === repo ? initialCheckout : undefined,
      branch: branch.trim() || undefined,
    });
    setBusy(false);
    if (agent) onClose();
    else setFailed(true);
  };

  const projects = ws.projects.some((p) => p.path === repo)
    ? ws.projects
    : [{ name: repo, path: repo }, ...ws.projects];

  // A model chosen in New Chat is a guided handoff to the existing terminal
  // integration. The draft cannot be sent automatically to that terminal.
  if (initialClaudeModel !== undefined) {
    const projectName = projects.find((item) => item.path === project)?.name ?? project;
    return (
      <dialog ref={dialog} className="new-agent agent-ui" aria-labelledby="claude-handoff-title"
        onCancel={(event) => { event.preventDefault(); onClose(); }}
        onClick={(event) => { if (event.target === event.currentTarget) onClose(); }}>
        <form onSubmit={(event) => void submit(event)}>
          <header>
            <h2 id="claude-handoff-title">Continue with Claude Code</h2>
            <IconTooltip label="Close"><button type="button" className="icon-button quiet" aria-label="Close" onClick={onClose}><X size={16} /></button></IconTooltip>
          </header>
          <p className="muted small">Claude Code opens in a separate terminal for {projectName}. Sign in and approve its requests there.</p>
          <label>
            Model
            <select value={claudeModel} onChange={(event) => setClaudeModel(event.target.value)}>
              <option value="">Claude Code default</option>
              <option value="sonnet">Sonnet</option>
              <option value="opus">Opus</option>
              <option value="haiku">Haiku</option>
            </select>
            <span className="muted small">Available models depend on your Claude Code account.</span>
          </label>
          {initialPrompt && <label>
            Your draft
            <textarea value={initialPrompt} readOnly rows={4} aria-label="Your draft" />
            <span className="muted small">Copy your draft and paste it into the terminal. It will not be sent automatically.</span>
          </label>}
          {initialPrompt && <div className="agent-copy-draft">
            <button type="button" onClick={() => { if (!navigator.clipboard?.writeText) { setCopyStatus("failed"); return; } void navigator.clipboard.writeText(initialPrompt).then(() => setCopyStatus("copied"), () => setCopyStatus("failed")); }}>Copy draft</button>
            <span className="muted small" role="status">{copyStatus === "copied" ? "Copied" : copyStatus === "failed" ? "Select the draft above and copy it manually." : ""}</span>
          </div>}
          <details className="agent-advanced">
            <summary>Advanced options</summary>
            <label>Command<input value={cmd} onChange={(event) => setCmd(event.target.value)} spellCheck={false} /></label>
            <label>Arguments<input value={args} onChange={(event) => setArgs(event.target.value)} spellCheck={false} /></label>
            <label>Branch<input value={branch} placeholder={`rig/${programName(cmd)}-N`} onChange={(event) => setBranch(event.target.value)} spellCheck={false} /></label>
          </details>
          {failed && <p role="alert" className="error small">Could not open Claude Code. Check that it is installed and try again.</p>}
          <footer>
            <button type="button" onClick={onClose}>Cancel</button>
            <button type="submit" className="primary" disabled={busy || !cmd.trim()}>{busy ? "Opening…" : "Open terminal"}</button>
          </footer>
        </form>
      </dialog>
    );
  }

  return (
    <dialog
      ref={dialog}
      className="new-agent agent-ui"
      aria-labelledby="new-agent-title"
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      onClick={(e) => {
        // A click on the backdrop lands on the dialog element itself.
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <form onSubmit={(e) => void submit(e)}>
        <header>
          <h2 id="new-agent-title">New agent</h2>
          <IconTooltip label="Close"><button type="button" className="icon-button quiet" aria-label="Close" onClick={onClose}>
            <X size={16} />
          </button></IconTooltip>
        </header>
        <p className="muted small">
          Runs in its own git worktree, on its own branch. Your checkout is not touched.
        </p>
        {failed && <p role="alert" className="error small">Could not start the agent. Check its configuration and try again.</p>}
        <div className="presets" role="group" aria-label="Presets">
          {choices.map((p) => {
            const Icon = p.icon;
            const on = cmd === p.cmd && args === p.args;
            return (
              <button
                type="button"
                key={p.name}
                className={`preset ${on ? "on" : ""}`}
                aria-pressed={on}
                onClick={() => {
                  setCmd(p.cmd);
                  setArgs(p.args);
                }}
              >
                <Icon size={18} />
                <span>{p.name}</span>
                <code>{p.cmd}</code>
              </button>
            );
          })}
        </div>
        <label>
          Command
          <input
            value={cmd}
            onChange={(e) => setCmd(e.target.value)}
            spellCheck={false}
            autoFocus
          />
        </label>
        <label>
          Arguments
          <input
            value={args}
            placeholder="optional"
            onChange={(e) => setArgs(e.target.value)}
            spellCheck={false}
          />
        </label>
        {cmd.trim() === "claude" && (
          <label>
            Claude model
            <select value={claudeModel} onChange={(e) => setClaudeModel(e.target.value)}>
              <option value="">Claude Code default</option>
              <option value="sonnet">Sonnet</option>
              <option value="opus">Opus</option>
              <option value="haiku">Haiku</option>
            </select>
            <span className="muted small">Model availability depends on your Claude Code account. Sign in and approve actions in the terminal.</span>
          </label>
        )}
        {initialPrompt && (
          <label>
            Your draft
            <textarea value={initialPrompt} readOnly rows={4} aria-label="Your draft" />
            <span className="muted small">Copy this draft and paste it into the terminal after starting Claude Code.</span>
          </label>
        )}
        <label>
          Branch
          <input
            value={branch}
            placeholder={`rig/${programName(cmd)}-N`}
            onChange={(e) => setBranch(e.target.value)}
            spellCheck={false}
          />
        </label>
        <label>
          Project
          <select value={project} onChange={(e) => setProject(e.target.value)}>
            {projects.map((p) => (
              <option key={p.path} value={p.path} title={p.path}>
                {p.name}
              </option>
            ))}
          </select>
        </label>
        <footer>
          <button type="button" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="primary" disabled={busy || !cmd.trim()}>
            {busy ? "Starting…" : "Start agent"}
          </button>
        </footer>
      </form>
    </dialog>
  );
}
