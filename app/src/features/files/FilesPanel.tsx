import { useEffect, useRef, useState } from "react";
import { ChevronDown, ChevronRight, FileText, Folder, RefreshCw } from "lucide-react";
import type { RigClient } from "../../lib/rpc";
import { PanelEmpty } from "../../components/ui/panel-empty";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import "./files.css";

export type OpenFileRequest = { path: string; line: number; requestId: number };
type Entry = { name: string; path: string; is_dir: boolean };

/** Read-only files for the active chat's actual worktree. */
export function FilesPanel({ client, repo, worktree, agentId, openFile, visible }: {
  client: RigClient;
  repo: string | null;
  worktree: string | null;
  agentId?: string;
  openFile: OpenFileRequest | null;
  visible: boolean;
}) {
  if (!repo || !worktree) return <PanelEmpty icon={Folder} title="No files yet" role="status">Files will appear when this chat has a worktree.</PanelEmpty>;
  // The key also prevents a response or selection from a previous chat being
  // shown while its successor's filesystem requests are in flight.
  return <WorktreeFiles key={`${repo}\0${worktree}\0${agentId ?? ""}`} client={client} repo={repo} worktree={worktree} agentId={agentId} openFile={openFile} visible={visible} />;
}

function WorktreeFiles({ client, repo, worktree, agentId, openFile, visible }: {
  client: RigClient; repo: string; worktree: string; agentId?: string; openFile: OpenFileRequest | null; visible: boolean;
}) {
  const [selected, setSelected] = useState<{ path: string; line?: number; requestId?: number } | null>(null);
  const [file, setFile] = useState<{ path: string; content: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [revision, setRevision] = useState(0);
  const viewer = useRef<HTMLDivElement>(null);

  // An agent may have changed the tree while another view was visible.
  useEffect(() => { if (visible) setRevision(value => value + 1); }, [visible]);
  useEffect(() => {
    if (openFile) setSelected(openFile);
  }, [openFile]);
  useEffect(() => {
    if (!selected) { setFile(null); setError(null); setLoading(false); return; }
    let cancelled = false;
    setLoading(true); setFile(null); setError(null);
    void client.call("worktree.read", { repo, worktree, path: selected.path, ...(agentId ? { agent_id: agentId } : {}) }).then(result => {
      if (!cancelled) { setFile(result); setLoading(false); }
    }).catch((e: unknown) => {
      if (!cancelled) { setError(e instanceof Error ? e.message : String(e)); setLoading(false); }
    });
    return () => { cancelled = true; };
  }, [client, repo, worktree, agentId, selected, revision]);
  useEffect(() => {
    if (file && selected?.line && viewer.current) {
      viewer.current.querySelector<HTMLElement>(`[data-line="${selected.line}"]`)?.scrollIntoView({ block: "center" });
    }
  }, [file, selected]);
  return <div className="files-panel">
    <div className="files-toolbar"><span>Worktree</span><IconTooltip label="Refresh files"><button type="button" onClick={() => setRevision(value => value + 1)} aria-label="Refresh files"><RefreshCw size={14} /></button></IconTooltip></div>
    <div className="files-tree" aria-label="Worktree files">
      <Directory key={revision} client={client} repo={repo} worktree={worktree} agentId={agentId} path="" depth={0} selected={selected?.path} onOpen={path => setSelected({ path })} />
    </div>
    <div className="files-viewer" aria-label="File viewer">
      {selected && <div className="files-path" title={selected.path}>{selected.path}{selected.line ? ` · Line ${selected.line}` : ""}</div>}
      {loading && <div className="files-empty" role="status">Loading file…</div>}
      {error && <div className="files-empty" role="alert">{error}</div>}
      {!selected && <PanelEmpty icon={FileText} title="No file selected">Select a file to view it.</PanelEmpty>}
      {file && <div className="files-code" ref={viewer} tabIndex={0} aria-label={`Contents of ${file.path}`}>
        <FileContents content={file.content} line={selected?.line} />
      </div>}
    </div>
  </div>;
}

// Render at most three text nodes instead of one DOM element per line. Even a
// small file can contain hundreds of thousands of empty lines.
function FileContents({ content, line }: { content: string; line?: number }) {
  if (!line || line < 1) return <pre>{content}</pre>;
  const lines = content.split("\n");
  if (line > lines.length) return <pre>{content}</pre>;
  const before = lines.slice(0, line - 1).join("\n");
  const after = lines.slice(line).join("\n");
  return <pre>{line > 1 && `${before}\n`}<span data-line={line} className="files-line-target">{lines[line - 1] || "\u200b"}</span>{line < lines.length && `\n${after}`}</pre>;
}

function Directory({ client, repo, worktree, agentId, path, depth, selected, onOpen }: {
  client: RigClient; repo: string; worktree: string; agentId?: string; path: string; depth: number;
  selected?: string; onOpen: (path: string) => void;
}) {
  const [entries, setEntries] = useState<Entry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  useEffect(() => {
    let cancelled = false;
    void client.call("worktree.list", { repo, worktree, path, ...(agentId ? { agent_id: agentId } : {}) }).then(result => {
      if (!cancelled) setEntries(result.entries);
    }).catch((e: unknown) => { if (!cancelled) setError(e instanceof Error ? e.message : String(e)); });
    return () => { cancelled = true; };
  }, [client, repo, worktree, agentId, path]);
  if (error) return <div className="files-tree-message" role="alert">{error}</div>;
  if (!entries) return <div className="files-tree-message" role="status">Loading files…</div>;
  if (!entries.length && !path) return <div className="files-tree-message">This worktree is empty.</div>;
  return <div role={path ? "group" : undefined}>{entries.map(entry => {
    const open = expanded.has(entry.path);
    return <div key={entry.path}>
      <button type="button" className={`files-entry ${selected === entry.path ? "files-entry-selected" : ""}`} style={{ paddingLeft: 8 + depth * 16 }}
        aria-expanded={entry.is_dir ? open : undefined} title={entry.path}
        onClick={() => { if (entry.is_dir) setExpanded(old => { const next = new Set(old); if (next.has(entry.path)) next.delete(entry.path); else next.add(entry.path); return next; }); else onOpen(entry.path); }}>
        {entry.is_dir ? <>{open ? <ChevronDown size={14} /> : <ChevronRight size={14} />}<Folder size={14} /></> : <><span className="files-indent" /><FileText size={14} /></>}
        <span>{entry.name}</span>
      </button>
      {entry.is_dir && open && <Directory client={client} repo={repo} worktree={worktree} agentId={agentId} path={entry.path} depth={depth + 1} selected={selected} onOpen={onOpen} />}
    </div>;
  })}</div>;
}
