// Acting on an agent's diff: commit it, merge it into the main checkout's
// branch, open a pull request, or discard it (after a confirm step).
// Results and errors show inline, under the bar.

import { useRef, useState } from "react";
import { GitCommitHorizontal, GitMerge, GitPullRequest, Trash2 } from "lucide-react";
import { useWorkspace } from "../../shell/store";
import type { AgentInfo } from "../../proto/AgentInfo";
import type { AgentShipInfoResult } from "../../proto/AgentShipInfoResult";
import { mergeSummary, shipError } from "./ship";

type Outcome = {
  tone: "ok" | "warn" | "error";
  text: string;
  paths?: string[];
  url?: string;
};

type Action = "commit" | "merge" | "pr" | "discard";

export function ShipBar({
  id,
  agent,
  info,
  onChanged,
}: {
  id: string;
  agent?: AgentInfo;
  info: AgentShipInfoResult | null;
  /** Reloads the diff and ship info after an action. */
  onChanged: () => Promise<void>;
}) {
  const { ship } = useWorkspace();
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState<Action | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const confirm = useRef<HTMLDialogElement>(null);
  const running = agent?.status.state === "running";
  const branch = agent?.branch ?? "this branch";

  async function act(action: Action, run: () => Promise<Outcome | null>) {
    setBusy(action);
    setOutcome(null);
    let done = false;
    try {
      setOutcome(await run());
      done = true;
    } catch (e) {
      setOutcome({ tone: "error", text: shipError(e) });
    } finally {
      setBusy(null);
    }
    // A discarded agent's tab is gone; nothing left to reload.
    if (!(action === "discard" && done)) await onChanged();
  }

  const canCommit = !busy && message.trim() !== "" && (info?.uncommitted ?? 0) > 0;
  const commit = () => {
    if (!canCommit) return;
    void act("commit", async () => {
      const { commit } = await ship.commit(id, message);
      setMessage("");
      return { tone: "ok", text: `Committed ${commit.slice(0, 8)} on ${branch}.` };
    });
  };

  const into = info?.into;
  const mergeTitle = !info
    ? "Loading…"
    : !into
    ? "The main checkout is not on a branch"
    : info.uncommitted > 0
      ? "Commit the changes first"
      : info.ahead === 0
        ? `${into} already has every commit of ${branch}`
        : `Merge ${info.ahead} commit${info.ahead === 1 ? "" : "s"} of ${branch} into ${into} in the main checkout`;

  return (
    <div className="ship">
      <div className="ship-bar">
        <textarea
          className="ship-message"
          rows={1}
          aria-label="Commit message"
          placeholder={
            info && info.uncommitted === 0 ? "Nothing to commit" : "Commit message (Ctrl+Enter)"
          }
          value={message}
          onChange={(e) => setMessage(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
              e.preventDefault();
              commit();
            }
          }}
        />
        <button
          className="icon-button primary"
          onClick={commit}
          disabled={!canCommit}
          title={
            info?.uncommitted
              ? `Stage and commit ${info.uncommitted} changed file${info.uncommitted === 1 ? "" : "s"}`
              : "No uncommitted changes"
          }
        >
          <GitCommitHorizontal size={14} /> {busy === "commit" ? "Committing…" : "Commit"}
        </button>
        <button
          className="icon-button"
          disabled={!!busy || !into || !info || info.ahead === 0 || info.uncommitted > 0}
          title={mergeTitle}
          onClick={() =>
            void act("merge", async () => {
              const result = await ship.merge(id);
              return result.outcome === "conflict"
                ? { tone: "warn", text: mergeSummary(result), paths: result.paths }
                : { tone: "ok", text: mergeSummary(result) };
            })
          }
        >
          <GitMerge size={14} /> {busy === "merge" ? "Merging…" : `Merge into ${into ?? "…"}`}
        </button>
        {info?.gh && (
          <button
            className="icon-button"
            disabled={!!busy || info.uncommitted > 0}
            title={
              info.uncommitted > 0
                ? "Commit the changes first"
                : `Push ${branch} to origin and open a pull request (gh)`
            }
            onClick={() =>
              void act("pr", async () => {
                const { url } = await ship.pr(id);
                return { tone: "ok", text: "Opened a pull request:", url };
              })
            }
          >
            <GitPullRequest size={14} /> {busy === "pr" ? "Opening…" : "Open PR"}
          </button>
        )}
        <button
          className="icon-button danger"
          disabled={!!busy}
          title={`Delete the worktree and the branch ${branch}`}
          onClick={() => confirm.current?.showModal()}
        >
          <Trash2 size={14} /> Discard…
        </button>
      </div>
      {outcome && (
        <div className={`ship-result ${outcome.tone}`} role="status">
          {outcome.text}
          {outcome.url && (
            <>
              {" "}
              <a href={outcome.url} target="_blank" rel="noreferrer">
                {outcome.url}
              </a>
            </>
          )}
          {outcome.paths && (
            <ul aria-label="Conflicting files">
              {outcome.paths.map((p) => (
                <li key={p}>{p}</li>
              ))}
            </ul>
          )}
        </div>
      )}
      <dialog ref={confirm} className="new-agent discard-agent" aria-label="Discard agent">
        <form method="dialog">
          <header>
            <h2>Discard {branch}?</h2>
          </header>
          <p className="muted">
            Deletes the worktree and the branch <code>{branch}</code>. Commits not merged
            elsewhere and uncommitted changes are lost.
            {running && " The agent is still running; it will be stopped."}
          </p>
          <footer>
            <button value="cancel" autoFocus>
              Cancel
            </button>
            <button
              className="danger-solid"
              value="discard"
              onClick={(e) => {
                e.preventDefault();
                confirm.current?.close();
                void act("discard", async () => {
                  await ship.discard(id, running);
                  return null;
                });
              }}
            >
              {running ? "Stop and discard" : "Discard branch"}
            </button>
          </footer>
        </form>
      </dialog>
    </div>
  );
}
