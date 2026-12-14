// The command palette (Ctrl+K / Cmd+K): a fuzzy-filtered list of commands.
// Arrow keys move, Enter runs, Esc or a click outside closes. Focus stays
// on the input while it is open (the list follows aria-activedescendant)
// and goes back where it was when it closes.

import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent, ReactNode } from "react";
import { fuzzyFilter } from "./fuzzy";
import "./palette.css";

export type Command = {
  id: string;
  label: string;
  /** Shown at the right, e.g. a group ("Project") or a shortcut. */
  hint?: string;
  icon?: ReactNode;
  run: () => void;
};

export function Palette({
  open,
  commands,
  onClose,
}: {
  open: boolean;
  commands: Command[];
  onClose: () => void;
}) {
  if (!open) return null;
  return <PaletteDialog commands={commands} onClose={onClose} />;
}

function PaletteDialog({ commands, onClose }: { commands: Command[]; onClose: () => void }) {
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const id = useId();
  const results = useMemo(() => fuzzyFilter(commands, query, (c) => c.label), [commands, query]);
  const current = Math.min(selected, results.length - 1);

  // Focus the input; give focus back to whatever had it on close.
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    input.current?.focus();
    return () => before?.focus?.();
  }, []);

  useLayoutEffect(() => {
    list.current
      ?.querySelector<HTMLElement>(`[data-index="${current}"]`)
      ?.scrollIntoView({ block: "nearest" });
  }, [current]);

  const runAt = (i: number) => {
    const hit = results[i];
    if (!hit) return;
    onClose();
    // After the dialog is gone and focus is back, so a command can move it.
    setTimeout(() => hit.item.run(), 0);
  };

  const onKey = (e: KeyboardEvent) => {
    const n = results.length;
    switch (e.key) {
      case "ArrowDown":
        e.preventDefault();
        if (n) setSelected((current + 1) % n);
        break;
      case "ArrowUp":
        e.preventDefault();
        if (n) setSelected((current - 1 + n) % n);
        break;
      case "Home":
        if (e.ctrlKey) {
          e.preventDefault();
          setSelected(0);
        }
        break;
      case "End":
        if (e.ctrlKey) {
          e.preventDefault();
          setSelected(Math.max(0, n - 1));
        }
        break;
      case "Enter":
        e.preventDefault();
        runAt(current);
        break;
      case "Escape":
        e.preventDefault();
        e.stopPropagation();
        onClose();
        break;
      case "Tab":
        // The input is the only stop; keep focus inside the dialog.
        e.preventDefault();
        break;
    }
  };

  const optionId = (i: number) => `${id}-opt-${i}`;
  return (
    <div className="palette-backdrop" onMouseDown={onClose}>
      <div
        className="palette"
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
        onMouseDown={(e) => {
          e.stopPropagation();
          // Clicks inside keep the input focused.
          if (e.target !== input.current) e.preventDefault();
        }}
        onKeyDown={onKey}
      >
        <input
          ref={input}
          className="palette-input"
          role="combobox"
          aria-expanded="true"
          aria-controls={`${id}-list`}
          aria-autocomplete="list"
          aria-activedescendant={results.length ? optionId(current) : undefined}
          placeholder="Type a command, a project, an agent or a build"
          value={query}
          spellCheck={false}
          onChange={(e) => {
            setQuery(e.target.value);
            setSelected(0);
          }}
        />
        <ul ref={list} id={`${id}-list`} className="palette-list" role="listbox" aria-label="Commands">
          {results.map(({ item, match }, i) => (
            <li
              key={item.id}
              id={optionId(i)}
              data-index={i}
              role="option"
              aria-selected={i === current}
              className={`palette-option ${i === current ? "selected" : ""}`}
              onMouseMove={() => i !== current && setSelected(i)}
              onClick={() => runAt(i)}
            >
              <span className="palette-icon" aria-hidden="true">
                {item.icon}
              </span>
              <span className="palette-label">{highlight(item.label, match.indices)}</span>
              {item.hint && <span className="palette-hint">{item.hint}</span>}
            </li>
          ))}
          {results.length === 0 && (
            <li className="palette-none" role="presentation">
              No matching commands
            </li>
          )}
        </ul>
      </div>
    </div>
  );
}

function highlight(text: string, indices: number[]): ReactNode {
  if (indices.length === 0) return text;
  const hit = new Set(indices);
  const parts: ReactNode[] = [];
  let run = "";
  let marked = false;
  const flush = (key: number) => {
    if (run) parts.push(marked ? <mark key={key}>{run}</mark> : run);
    run = "";
  };
  for (let i = 0; i < text.length; i++) {
    const m = hit.has(i);
    if (m !== marked) {
      flush(i);
      marked = m;
    }
    run += text[i];
  }
  flush(text.length);
  return parts;
}
