// Shared command bar for the sidebar and Cmd/Ctrl+K.
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Command as CommandRoot, CommandInput, CommandItem, CommandList } from "../../components/ui/command";
import { fuzzyFilter } from "./fuzzy";
import "./palette.css";

export type Command = { id: string; label: string; hint?: string; icon?: ReactNode; run?: () => void; children?: Command[] };

export function Palette({ open, commands, onClose }: { open: boolean; commands: Command[]; onClose: () => void }) {
  if (!open) return null;
  return createPortal(<PaletteDialog commands={commands} onClose={onClose} />, document.body);
}

function PaletteDialog({ commands, onClose }: { commands: Command[]; onClose: () => void }) {
  const [query, setQuery] = useState("");
  const [pages, setPages] = useState<Command[]>([]);
  const page = pages.at(-1);
  const input = useRef<HTMLInputElement>(null);
  const dialog = useRef<HTMLDivElement>(null);
  const results = useMemo(() => {
    const searchable = page?.children ?? (query.trim() ? commands.flatMap(c => c.children ? [c, ...c.children] : [c]) : commands);
    return fuzzyFilter(searchable, query, c => c.label);
  }, [commands, page, query]);
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    input.current?.focus();
    return () => before?.focus?.();
  }, []);
  const run = (command: Command) => {
    if (command.children) { setPages(old => [...old, command]); setQuery(""); input.current?.focus(); return; }
    onClose(); setTimeout(() => command.run?.(), 0);
  };
  return (
    <div className="palette-backdrop" onMouseDown={onClose}>
      <div ref={dialog} className="palette-shell" role="dialog" aria-modal="true" aria-label="Command palette"
        onMouseDown={e => e.stopPropagation()}
        onKeyDown={e => {
          if (e.key === "Escape") {
            e.preventDefault(); e.stopPropagation();
            if (pages.length) { setPages(old => old.slice(0, -1)); setQuery(""); input.current?.focus(); } else onClose();
          } else if (e.key === "Tab") {
            const stops = [...(dialog.current?.querySelectorAll<HTMLElement>('[data-breadcrumb-link], input:not(:disabled)') ?? [])];
            if (!stops.length) return;
            const current = stops.indexOf(document.activeElement as HTMLElement);
            const next = e.shiftKey ? (current <= 0 ? stops.length - 1 : current - 1) : (current + 1) % stops.length;
            e.preventDefault(); stops[next]?.focus();
          }
        }}>
        {page && <nav className="palette-breadcrumb" aria-label="Command path">
          <button type="button" data-breadcrumb-link onClick={() => { setPages([]); setQuery(""); input.current?.focus(); }}>Commands</button>
          {pages.map((entry, index) => <span className="palette-breadcrumb-step" key={`${entry.id}-${index}`}>
            <span aria-hidden="true">/</span>
            {index === pages.length - 1 ? <span aria-current="page">{entry.label}</span> : <button type="button" data-breadcrumb-link onClick={() => { setPages(old => old.slice(0, index + 1)); setQuery(""); input.current?.focus(); }}>{entry.label}</button>}
          </span>)}
        </nav>}
        <div className="palette">
        <CommandRoot className="palette-command" shouldFilter={false} loop>
          <CommandInput ref={input} className="palette-input" placeholder="Search projects, agents, builds or commands" value={query} onValueChange={setQuery} spellCheck={false} />
          <CommandList className="palette-list" aria-label={page ? `${page.label} options` : "Commands"}>
            {results.map(({ item, match }) => <CommandItem key={item.id} value={item.id} className="palette-option" onSelect={() => run(item)}>
              <span className="palette-icon" aria-hidden="true">{item.icon}</span>
              <span className="palette-label">{highlight(item.label, match.indices)}</span>
              {item.hint && <span className="palette-hint">{item.hint}</span>}
            </CommandItem>)}
            {results.length === 0 && <div className="palette-none">No matching commands</div>}
          </CommandList>
          <div className="palette-footer" aria-hidden="true"><span><kbd>esc</kbd> {page ? "back" : "close"}</span><span><kbd>↑</kbd> <kbd>↓</kbd> navigate</span><span><kbd>↵</kbd> open</span></div>
        </CommandRoot>
        </div>
      </div>
    </div>
  );
}

function highlight(text: string, indices: number[]): ReactNode {
  const hit = new Set(indices);
  const parts: ReactNode[] = [];
  let run = ""; let marked = false;
  const flush = (key: number) => { if (run) parts.push(marked ? <mark key={key}>{run}</mark> : run); run = ""; };
  for (let i = 0; i < text.length; i++) { const m = hit.has(i); if (m !== marked) { flush(i); marked = m; } run += text[i]; }
  flush(text.length); return parts;
}
