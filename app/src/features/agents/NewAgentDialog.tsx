// The new-agent dialog: pick a preset (Claude Code, Codex, a shell) or
// type a command, and start it in its own worktree of a project.
//
// `NewAgentButton` is the sidebar's "+ Agent" button with the dialog.

import { useEffect, useRef, useState } from "react";
import type { FormEvent } from "react";
import { Bot, Sparkles, SquareTerminal, X, type LucideIcon } from "lucide-react";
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

/** "+ Agent" for a project; opens the dialog with that project chosen. */
export function NewAgentButton({ repo }: { repo: string }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button className="link" onClick={() => setOpen(true)}>
        + Agent
      </button>
      {open && <NewAgentDialog repo={repo} onClose={() => setOpen(false)} />}
    </>
  );
}

export function NewAgentDialog({ repo, onClose }: { repo: string; onClose: () => void }) {
  const ws = useWorkspace();
  const dialog = useRef<HTMLDialogElement>(null);
  const choices = presets(ws.node?.os);
  const [cmd, setCmd] = useState(choices[0].cmd);
  const [args, setArgs] = useState(choices[0].args);
  const [branch, setBranch] = useState("");
  const [project, setProject] = useState(repo);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!cmd.trim() || busy) return;
    setBusy(true);
    const agent = await ws.spawnAgent({
      cmd: cmd.trim(),
      args: splitArgs(args),
      repo: project,
      branch: branch.trim() || undefined,
    });
    setBusy(false);
    if (agent) onClose();
  };

  const projects = ws.projects.some((p) => p.path === repo)
    ? ws.projects
    : [{ name: repo, path: repo }, ...ws.projects];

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
          <button type="button" className="icon-button quiet" title="Close" onClick={onClose}>
            <X size={16} />
          </button>
        </header>
        <p className="muted small">
          Runs in its own git worktree, on its own branch. Your checkout is not touched.
        </p>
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
