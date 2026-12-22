// A job's log: tinted error and warning lines, search (Ctrl+F, Enter /
// Shift+Enter, Esc) and follow-tail. Fast on large logs: the text renders
// in memoised chunks of lines, so an appended line re-renders only the last
// chunk, and off-screen chunks skip layout (`content-visibility`).

import { memo, useCallback, useDeferredValue, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent as ReactKeyboardEvent } from "react";
import { ArrowDownToLine, ChevronDown, ChevronUp, Search, X } from "lucide-react";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { chunkLog, findMatches, highlightParts, lineKind } from "./logText";

export type LogControls = {
  follow: boolean;
  setFollow: (follow: boolean) => void;
  finding: boolean;
  setFinding: (finding: boolean) => void;
  /** Bumped to focus the find field again when it is already open. */
  focusFind: number;
  openFind: () => void;
};

export function useLogControls(): LogControls {
  const [follow, setFollow] = useState(true);
  const [finding, setFinding] = useState(false);
  const [focusFind, setFocusFind] = useState(0);
  const openFind = useCallback(() => {
    setFinding(true);
    setFocusFind((n) => n + 1);
  }, []);
  return { follow, setFollow, finding, setFinding, focusFind, openFind };
}

/** Search and follow-tail buttons, for a header beside the log. */
export function LogActions({ controls }: { controls: LogControls }) {
  return (
    <>
      <IconTooltip label="Find in the log (Ctrl+F)"><button
        className={`out-btn ${controls.finding ? "on" : ""}`}
        aria-label="Find in the log"
        onClick={() => (controls.finding ? controls.setFinding(false) : controls.openFind())}
      >
        <Search size={14} />
      </button></IconTooltip>
      <IconTooltip label={controls.follow ? "Following the end of the log" : "Follow the end of the log"}><button
        className={`out-btn ${controls.follow ? "on" : ""}`}
        aria-label="Follow the end of the log"
        aria-pressed={controls.follow}
        onClick={() => controls.setFollow(!controls.follow)}
      >
        <ArrowDownToLine size={14} />
      </button></IconTooltip>
    </>
  );
}

const isFindKey = (e: KeyboardEvent | ReactKeyboardEvent) =>
  (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "f";

type Props = {
  text: string;
  controls: LogControls;
  visible: boolean;
  /** Shown when the text is empty. */
  empty: string;
  /** Ctrl+F anywhere outside another log, field or terminal opens this log's search. */
  globalFind?: boolean;
};

export function LogView({ text, controls, visible, empty, globalFind = false }: Props) {
  const { follow, setFollow, finding, setFinding, focusFind, openFind } = controls;
  const scroller = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const shownQuery = useDeferredValue(finding ? query : "");

  const chunks = useMemo(() => chunkLog(text), [text]);
  const matches = useMemo(() => findMatches(text, shownQuery), [text, shownQuery]);
  const current = matches.length ? matches[Math.min(index, matches.length - 1)] : null;
  const currentKey = current ? `${current.line}:${current.col}` : "";
  // A navigation (not new text) scrolls the current match into view.
  const [jump, setJump] = useState(0);

  useEffect(() => {
    if (!finding || !focusFind) return;
    input.current?.focus();
    input.current?.select();
  }, [finding, focusFind]);

  useEffect(() => {
    if (!globalFind || !visible) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || !isFindKey(e)) return;
      const t = e.target as HTMLElement | null;
      if (t?.closest?.(".log-view, .xterm, input, textarea, select")) return;
      e.preventDefault();
      openFind();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [globalFind, visible, openFind]);

  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && follow && visible) el.scrollTop = el.scrollHeight;
  }, [text, follow, visible]);

  // The pane resizing (the drawer opening) or chunks taking their real
  // height once rendered move the end: stay on it while following.
  const followRef = useRef(follow);
  followRef.current = follow;
  useEffect(() => {
    const el = scroller.current;
    const content = el?.firstElementChild;
    if (!el || !content) return;
    const observer = new ResizeObserver(() => {
      if (followRef.current) el.scrollTop = el.scrollHeight;
    });
    observer.observe(el);
    observer.observe(content);
    return () => observer.disconnect();
  }, [visible, text === ""]);

  useLayoutEffect(() => {
    if (!jump || !finding) return;
    const mark = scroller.current?.querySelector("mark.current");
    mark?.scrollIntoView({ block: "center" });
    // Also after a deferred search catches up with the typed query.
  }, [jump, finding, currentKey]);

  // Only the user scrolling away stops following; layout shifts do not.
  const userScrolled = useRef(0);
  const markUser = () => {
    userScrolled.current = Date.now();
  };
  const onScroll = () => {
    const el = scroller.current;
    if (!el) return;
    const atEnd = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
    if (atEnd && !follow) setFollow(true);
    else if (!atEnd && follow && Date.now() - userScrolled.current < 600) setFollow(false);
  };

  const go = (step: number) => {
    if (!matches.length) return;
    const at = current ? matches.indexOf(current) : 0;
    setIndex((at + step + matches.length) % matches.length);
    setFollow(false);
    setJump((n) => n + 1);
  };

  const onFindKey = (e: ReactKeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") {
      e.preventDefault();
      go(e.shiftKey ? -1 : 1);
    } else if (e.key === "Escape") {
      e.preventDefault();
      setFinding(false);
      scroller.current?.focus();
    }
  };

  const onRootKey = (e: ReactKeyboardEvent) => {
    if (isFindKey(e)) {
      e.preventDefault();
      e.stopPropagation();
      openFind();
    }
  };

  return (
    <div className="log-view" onKeyDown={onRootKey}>
      {finding && (
        <div className="log-find" role="search">
          <Search size={13} className="muted" />
          <input
            ref={input}
            value={query}
            placeholder="Find"
            aria-label="Find in the log"
            spellCheck={false}
            onChange={(e) => {
              setQuery(e.target.value);
              setIndex(0);
              setFollow(false);
              setJump((n) => n + 1);
            }}
            onKeyDown={onFindKey}
          />
          <span className="log-find-count muted small">
            {shownQuery
              ? matches.length
                ? `${matches.indexOf(current!) + 1} of ${matches.length}`
                : "No results"
              : ""}
          </span>
          <IconTooltip label="Previous (Shift+Enter)"><button className="out-btn" aria-label="Previous match" onClick={() => go(-1)}>
            <ChevronUp size={14} />
          </button></IconTooltip>
          <IconTooltip label="Next (Enter)"><button className="out-btn" aria-label="Next match" onClick={() => go(1)}>
            <ChevronDown size={14} />
          </button></IconTooltip>
          <IconTooltip label="Close (Esc)"><button className="out-btn" aria-label="Close find" onClick={() => setFinding(false)}>
            <X size={14} />
          </button></IconTooltip>
        </div>
      )}
      <div
        className="log-scroll"
        ref={scroller}
        onScroll={onScroll}
        onWheel={markUser}
        onPointerDown={markUser}
        onTouchMove={markUser}
        onKeyDown={markUser}
        tabIndex={0}
      >
        {text ? (
          <div className="log-content">
            {chunks.map((c, i) => {
              const next = chunks[i + 1]?.start ?? Infinity;
              const mine = current && current.line >= c.start && current.line < next;
              return (
                <LogChunk
                  key={c.start}
                  start={c.start}
                  text={c.text}
                  query={shownQuery}
                  current={mine ? currentKey : ""}
                />
              );
            })}
          </div>
        ) : (
          <div className="log-empty muted">{empty}</div>
        )}
      </div>
    </div>
  );
}

const LogChunk = memo(function LogChunk({
  start,
  text,
  query,
  current,
}: {
  start: number;
  text: string;
  query: string;
  /** `line:col` of the current match when it is in this chunk. */
  current: string;
}) {
  const lines = text.split("\n");
  return (
    <div className="log-chunk" style={{ containIntrinsicSize: `auto ${lines.length * 17}px` }}>
      {lines.map((line, i) => {
        const n = start + i;
        const kind = lineKind(line);
        return (
          <div key={i} className={`log-line ${kind ? "k-" + kind : ""}`} data-line={n}>
            {query && line.toLowerCase().includes(query.toLowerCase())
              ? highlightParts(line, query).map((p, j) =>
                  p.hit ? (
                    <mark key={j} className={current === `${n}:${p.col}` ? "current" : undefined}>
                      {p.text}
                    </mark>
                  ) : (
                    p.text
                  ),
                )
              : line || " "}
          </div>
        );
      })}
    </div>
  );
});
