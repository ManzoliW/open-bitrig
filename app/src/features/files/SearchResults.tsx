// What the Files panel shows in place of the tree while something is typed
// in its search box: files with a matching name, then the lines with the text.
import { useEffect, useMemo, useState } from "react";
import { FileText } from "lucide-react";
import { errorText, type RigClient } from "../../lib/rpc";
import type { WorktreeSearchResult } from "../../proto/WorktreeSearchResult";
import { findFiles, parts, ranges, type Part } from "./search";

/** The folder that is searched, as the `worktree.*` methods take it. */
export type Place = { repo: string; worktree: string; agent_id?: string };
export type SearchOptions = { matchCase: boolean; regex: boolean };

const MAX_NAMES = 8;
/** Typing goes on for a moment before the files are read. */
const DELAY = 200;

export function SearchResults({ client, place, query, options, revision, selected, onOpen }: {
  client: RigClient; place: Place; query: string; options: SearchOptions; revision: number;
  selected?: { path: string; line?: number }; onOpen: (path: string, line?: number) => void;
}) {
  const { repo, worktree, agent_id } = place;
  const { matchCase, regex } = options;
  const [paths, setPaths] = useState<string[] | null>(null);
  const [result, setResult] = useState<WorktreeSearchResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(true);

  useEffect(() => {
    let stale = false;
    client.call("worktree.files", { repo, worktree, path: "", ...(agent_id ? { agent_id } : {}) })
      .then(found => { if (!stale) setPaths(found.paths); })
      // The text search says what is wrong with the folder.
      .catch(() => { if (!stale) setPaths([]); });
    return () => { stale = true; };
  }, [client, repo, worktree, agent_id, revision]);

  useEffect(() => {
    let stale = false;
    setBusy(true);
    const timer = setTimeout(() => {
      client.call("worktree.search", { repo, worktree, query, match_case: matchCase, regex, ...(agent_id ? { agent_id } : {}) })
        .then(found => { if (!stale) { setResult(found); setError(null); setBusy(false); } })
        .catch((e: unknown) => { if (!stale) { setResult(null); setError(errorText(e)); setBusy(false); } });
    }, DELAY);
    return () => { stale = true; clearTimeout(timer); };
  }, [client, repo, worktree, agent_id, query, matchCase, regex, revision]);

  const names = useMemo(() => findFiles(paths ?? [], query, MAX_NAMES), [paths, query]);
  const lines = result?.files.reduce((sum, file) => sum + file.lines.length, 0) ?? 0;
  const some = result?.truncated || result?.files.some(file => file.more);
  const summary = busy ? "Searching…" : error ? "" : lines === 0
    ? (result?.truncated ? "The search stopped before it found anything" : "No matching text")
    : `${lines}${some ? "+" : ""} ${lines === 1 ? "line" : "lines"} in ${result!.files.length}${result!.truncated ? "+" : ""} ${result!.files.length === 1 ? "file" : "files"}`;

  return <div className="files-results">
    {names.length > 0 && <section aria-label="Files by name">
      <h3 className="files-results-title">Files</h3>
      {names.map(({ path, indices }) => <button key={path} type="button" data-result title={path}
        className={`files-entry ${selected?.path === path && !selected.line ? "files-entry-selected" : ""}`} onClick={() => onOpen(path)}>
        <FileText size={14} /><span className="files-result-path"><Marked parts={parts(path, ranges(indices))} /></span>
      </button>)}
    </section>}
    <section aria-label="Text in files">
      <h3 className="files-results-title">Text <span role="status">{summary}</span></h3>
      {error && <div className="files-tree-message" role="alert">{error}</div>}
      {result?.files.map(file => <div key={file.path} role="group" aria-label={file.path}>
        <div className="files-result-file" title={file.path}>{file.path}</div>
        {file.lines.map(line => <button key={line.line} type="button" data-result
          className={`files-entry files-result-line ${selected?.path === file.path && selected.line === line.line ? "files-entry-selected" : ""}`}
          onClick={() => onOpen(file.path, line.line)}>
          <span className="files-result-number">{line.line}</span><span className="files-result-text"><Marked parts={parts(line.text, line.ranges)} /></span>
        </button>)}
        {file.more && <div className="files-tree-message">More lines match in this file.</div>}
      </div>)}
      {!busy && result?.truncated && lines > 0 && <div className="files-tree-message">There are more matches. Type more to narrow them down.</div>}
    </section>
  </div>;
}

function Marked({ parts }: { parts: Part[] }) {
  return <>{parts.map((part, i) => part.marked ? <mark key={i}>{part.text}</mark> : part.text)}</>;
}
