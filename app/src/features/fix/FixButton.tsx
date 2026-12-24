// "Fix with agent": sends a failed job's issues (or the end of its log) to
// an agent's terminal and shows that agent. One running agent in the
// project gets them at once; several get a picker (the one whose worktree
// was built first, else the newest); none offers to start Claude Code with
// the issues as its prompt.

import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { Bot, Sparkles } from "lucide-react";
import type { JobState } from "../../lib/jobs";
import type { AgentInfo } from "../../proto/AgentInfo";
import type { Diagnostic } from "../../proto/Diagnostic";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { useWorkspace } from "../../shell/store";
import { builtBy, fixMessage, fixTarget } from "./fix";
import "./fix.css";

/** The part of a job that is sent; an audit's findings have the same shape. */
export type FixJob = Pick<JobState, "log" | "diagnostics"> & { info: Pick<JobState["info"], "kind" | "title" | "project"> };

type Props = {
  job: FixJob;
  /** Only these issues (one row's); default: all of the job's. */
  issues?: Diagnostic[];
  /** The button's text; with `compact`, its tooltip and accessible name. */
  label: string;
  /** An icon-only button, for an issue row. */
  compact?: boolean;
  className?: string;
};

export function FixButton({ job, issues, label, compact, className }: Props) {
  const ws = useWorkspace();
  const button = useRef<HTMLButtonElement>(null);
  const [menu, setMenu] = useState<{ agents: AgentInfo[]; repo: string } | null>(null);
  const [busy, setBusy] = useState(false);

  const send = async (agent: AgentInfo) => {
    setMenu(null);
    setBusy(true);
    await ws.sendToAgent(agent.id, fixMessage(job, issues));
    setBusy(false);
  };
  const startClaude = async (repo: string) => {
    setMenu(null);
    setBusy(true);
    await ws.spawnAgent({ cmd: "claude", args: [fixMessage(job, issues)], repo });
    setBusy(false);
  };
  const click = () => {
    if (menu) return setMenu(null);
    const target = fixTarget(ws.agents, job.info.project);
    if (target.agents.length === 1) void send(target.agents[0]);
    else setMenu(target);
  };

  const trigger = <button
        ref={button}
        className={`fix-btn ${compact ? "compact" : ""} ${className ?? ""}`}
        title={compact ? undefined : "Send the issues to an agent's terminal"}
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={menu !== null}
        disabled={busy}
        onClick={click}
      >
        <Bot size={compact ? 13 : 14} />
        {!compact && <span>{label}</span>}
      </button>;

  return (
    <>
      {compact ? <IconTooltip label={label} disabled={busy}>{trigger}</IconTooltip> : trigger}
      {menu && (
        <FixMenu
          anchor={button.current}
          agents={menu.agents}
          built={builtBy(ws.agents, job.info.project)?.id ?? null}
          onPick={(a) => void send(a)}
          onStart={() => void startClaude(menu.repo)}
          onClose={() => setMenu(null)}
        />
      )}
    </>
  );
}

function FixMenu({
  anchor,
  agents,
  built,
  onPick,
  onStart,
  onClose,
}: {
  anchor: HTMLElement | null;
  agents: AgentInfo[];
  built: string | null;
  onPick: (agent: AgentInfo) => void;
  onStart: () => void;
  onClose: () => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  const [style, setStyle] = useState<CSSProperties>({ visibility: "hidden" });

  // Under the button, or above it near the bottom of the window (the drawer).
  useLayoutEffect(() => {
    if (!anchor || !box.current) return;
    const at = anchor.getBoundingClientRect();
    const height = box.current.offsetHeight;
    const right = Math.max(8, window.innerWidth - at.right);
    const below = at.bottom + 4 + height < window.innerHeight;
    setStyle(below ? { top: at.bottom + 4, right } : { bottom: window.innerHeight - at.top + 4, right });
  }, [anchor]);

  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => {
    box.current?.querySelector<HTMLButtonElement>("button")?.focus();
    const onDown = (e: PointerEvent) => {
      const t = e.target as Node;
      if (!box.current?.contains(t) && !anchor?.contains(t)) close.current();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close.current();
    };
    window.addEventListener("pointerdown", onDown, true);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointerdown", onDown, true);
      window.removeEventListener("keydown", onKey);
    };
  }, [anchor]);

  return (
    <div ref={box} className="fix-menu" role="menu" aria-label="Send to agent" style={style}>
      {agents.length > 0 ? (
        <>
          <div className="fix-menu-head muted">Send to agent</div>
          {agents.map((a) => (
            <button key={a.id} role="menuitem" className="fix-menu-item" onClick={() => onPick(a)}>
              <Bot size={13} />
              <span className="fix-menu-name">
                {a.cmd} · {a.branch}
              </span>
              {a.id === built && <span className="fix-menu-tag">built</span>}
            </button>
          ))}
        </>
      ) : (
        <>
          <div className="fix-menu-head muted">No agent is running in this project.</div>
          <button role="menuitem" className="fix-menu-item" onClick={onStart}>
            <Sparkles size={13} />
            <span className="fix-menu-name">Start Claude Code with these errors</span>
          </button>
        </>
      )}
    </div>
  );
}
