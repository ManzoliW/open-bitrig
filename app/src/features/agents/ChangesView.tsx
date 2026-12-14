// What an agent changed in its worktree (`agent.diff`): the files with
// their +/- counts, the selected file's diff, and the ship bar to commit,
// merge or discard the work.

import { useCallback, useEffect, useMemo, useState } from "react";
import { RefreshCw } from "lucide-react";
import type { RigClient } from "../../lib/rpc";
import type { AgentDiffResult } from "../../proto/AgentDiffResult";
import type { AgentInfo } from "../../proto/AgentInfo";
import type { AgentShipInfoResult } from "../../proto/AgentShipInfoResult";
import type { DiffFile } from "../../proto/DiffFile";
import { useWorkspace } from "../../shell/store";
import { ShipBar } from "./ShipBar";
import { diffLines, splitPatch, type DiffLine } from "./diff";

/** Lines drawn before "Show all": keeps huge files from stalling the UI. */
const FIRST_LINES = 2000;

const STATUS_LETTER: Record<DiffFile["status"], string> = {
  added: "A",
  modified: "M",
  deleted: "D",
  renamed: "R",
};

export function ChangesView({
  client,
  id,
  agent,
  visible,
}: {
  client: RigClient;
  id: string;
  agent?: AgentInfo;
  visible: boolean;
}) {
  const { ship } = useWorkspace();
  const [diff, setDiff] = useState<AgentDiffResult | null>(null);
  const [info, setInfo] = useState<AgentShipInfoResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const [d, i] = await Promise.all([client.call("agent.diff", { id }), ship.info(id)]);
      setDiff(d);
      setInfo(i);
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, [client, id, ship]);

  // Fresh every time the view is shown.
  useEffect(() => {
    if (visible) void load();
  }, [visible, load]);

  const patches = useMemo(() => splitPatch(diff?.patch ?? ""), [diff]);
  const files = diff?.files ?? [];
  const current = files.find((f) => f.path === selected) ?? files[0];
  const totals = files.reduce((t, f) => [t[0] + f.additions, t[1] + f.deletions], [0, 0]);

  return (
    <div className="changes">
      <div className="changes-head">
        <span>
          {diff
            ? files.length === 0
              ? "No changes yet"
              : `${files.length} file${files.length === 1 ? "" : "s"} changed`
            : "Changes"}
        </span>
        {files.length > 0 && (
          <span className="counts">
            <Counts add={totals[0]} del={totals[1]} />
          </span>
        )}
        {diff && (
          <span className="muted small" title={diff.base}>
            since {diff.base.slice(0, 8)}
          </span>
        )}
        <span className="spacer" />
        <button
          className="icon-button"
          onClick={() => void load()}
          disabled={loading}
          title="Refresh the changes"
        >
          <RefreshCw size={14} className={loading ? "spin" : ""} /> Refresh
        </button>
      </div>
      <ShipBar id={id} agent={agent} info={info} onChanged={load} />
      {error && <div className="changes-error error">{error}</div>}
      {diff?.truncated && (
        <div className="changes-note muted small">
          The diff is too large to show in full; later files may have no text.
        </div>
      )}
      {files.length > 0 && current && (
        <div className="changes-body">
          <ul className="change-files" aria-label="Changed files">
            {files.map((f) => (
              <li key={f.path}>
                <button
                  className={`change-file ${f === current ? "active" : ""}`}
                  onClick={() => setSelected(f.path)}
                  title={f.old_path ? `${f.old_path} → ${f.path}` : f.path}
                >
                  <span className={`change-status ${f.status}`}>{STATUS_LETTER[f.status]}</span>
                  <span className="change-path">
                    <span className="change-name">{baseName(f.path)}</span>
                    <span className="change-dir">{dirName(f.path)}</span>
                  </span>
                  <span className="counts">
                    {f.binary ? (
                      <span className="muted">bin</span>
                    ) : (
                      <Counts add={f.additions} del={f.deletions} />
                    )}
                  </span>
                </button>
              </li>
            ))}
          </ul>
          <FileDiffView key={current.path} file={current} text={patches.get(current.path)} />
        </div>
      )}
    </div>
  );
}

function FileDiffView({ file, text }: { file: DiffFile; text: string | undefined }) {
  const [all, setAll] = useState(false);
  const lines = useMemo(() => (text ? diffLines(text) : []), [text]);
  const body = lines.filter((l) => l.kind !== "meta");
  const shown = all ? body : body.slice(0, FIRST_LINES);
  return (
    <div className="file-diff" aria-label={`Diff of ${file.path}`}>
      <div className="file-diff-head">
        {file.old_path ? (
          <>
            <span className="muted">{file.old_path} →</span> {file.path}
          </>
        ) : (
          file.path
        )}
      </div>
      {file.binary ? (
        <p className="muted file-diff-empty">Binary file; no text to show.</p>
      ) : !text ? (
        <p className="muted file-diff-empty">
          {file.status === "renamed" ? "Renamed without changes." : "No text for this file (the diff was cut short)."}
        </p>
      ) : (
        <div className="diff-lines" role="table">
          {shown.map((line, i) => (
            <Line key={i} line={line} />
          ))}
          {shown.length < body.length && (
            <button className="link diff-more" onClick={() => setAll(true)}>
              Show all {body.length} lines
            </button>
          )}
        </div>
      )}
    </div>
  );
}

function Line({ line }: { line: DiffLine }) {
  const sign = line.kind === "add" ? "+" : line.kind === "del" ? "−" : " ";
  return (
    <div className={`diff-line ${line.kind}`} role="row">
      <span className="ln">{line.old ?? ""}</span>
      <span className="ln">{line.new ?? ""}</span>
      <span className="sign">{line.kind === "hunk" ? "" : sign}</span>
      <span className="code">{line.text}</span>
    </div>
  );
}

/** `+3 −1`; a zero is muted so colour marks only real changes. */
function Counts({ add, del }: { add: number; del: number }) {
  return (
    <>
      <span className={add ? "plus" : "muted"}>+{add}</span>{" "}
      <span className={del ? "minus" : "muted"}>−{del}</span>
    </>
  );
}

function baseName(path: string): string {
  return path.slice(path.lastIndexOf("/") + 1);
}

function dirName(path: string): string {
  const i = path.lastIndexOf("/");
  return i < 0 ? "" : path.slice(0, i);
}
