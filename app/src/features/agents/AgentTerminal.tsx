// One agent's terminal: xterm.js attached to a rigd session.

import { useEffect, useRef } from "react";
import { Terminal, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import "@xterm/xterm/css/xterm.css";
import type { RigClient } from "../../lib/rpc";
import { fromBase64, latin1, toBase64, utf8 } from "../../lib/bytes";

export const FONT =
  'ui-monospace, "SF Mono", SFMono-Regular, Menlo, "Cascadia Mono", Consolas, "Liberation Mono", monospace';

/** Resizing reflows the whole scrollback, so wait for the drag to settle. */
const RESIZE_DEBOUNCE_MS = 120;

/** xterm colours from the app's design tokens, so the terminal follows the theme. */
export function terminalTheme(): ITheme {
  const css = getComputedStyle(document.documentElement);
  const v = (name: string) => css.getPropertyValue(name).trim();
  const light = css.colorScheme.includes("light");
  const theme: ITheme = {
    background: v("--bg"),
    foreground: v("--text"),
    cursor: v("--accent"),
    cursorAccent: v("--bg"),
    selectionBackground: v("--hover"),
    red: v("--red"),
    green: v("--green"),
    yellow: v("--yellow"),
    blue: v("--terminal-blue"),
  };
  if (light) {
    // xterm's defaults assume a dark background: white text would vanish.
    theme.white = v("--muted");
    theme.brightWhite = v("--muted");
    theme.black = v("--text");
    theme.brightBlack = v("--muted");
  }
  return theme;
}

/** Calls `fn` when the OS theme or the page's `data-theme` changes. */
function onThemeChange(fn: () => void): () => void {
  const media = window.matchMedia("(prefers-color-scheme: light)");
  media.addEventListener("change", fn);
  const observer = new MutationObserver(fn);
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
  return () => {
    media.removeEventListener("change", fn);
    observer.disconnect();
  };
}

type Props = {
  client: RigClient;
  id: string;
  visible: boolean;
  onExit: () => void;
};

export function AgentTerminal({ client, id, visible, onExit }: Props) {
  const container = useRef<HTMLDivElement>(null);
  const fitRef = useRef<(() => void) | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const onExitRef = useRef(onExit);
  onExitRef.current = onExit;

  useEffect(() => {
    const element = container.current;
    if (!element) {
      return;
    }
    const term = new Terminal({
      allowProposedApi: true,
      cursorBlink: true,
      fontFamily: FONT,
      fontSize: 13,
      scrollback: 5000,
      theme: terminalTheme(),
    });
    termRef.current = term;
    const offTheme = onThemeChange(() => {
      term.options.theme = terminalTheme();
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.loadAddon(new Unicode11Addon());
    term.unicode.activeVersion = "11";
    term.open(element);

    // Output can arrive before the attach reply; hold it until the
    // scrollback is on screen so the bytes stay in order.
    type Pending = { data: Uint8Array } | { exit: number | null };
    let queue: Pending[] | null = [];
    // The terminal answers queries it finds in what it is given (cursor
    // position, device attributes, colours). Replies to replayed scrollback
    // would be typed into the live program, so they are dropped.
    let replaying = true;
    let exited = false;
    let disposed = false;

    const showExit = (code: number | null) => {
      exited = true;
      const how = code === null ? "killed" : `exited with code ${code}`;
      term.write(`\r\n\x1b[2m[process ${how}]\x1b[0m\r\n`);
      onExitRef.current();
    };
    const apply = (item: Pending) => {
      if ("data" in item) {
        term.write(item.data);
      } else {
        showExit(item.exit);
      }
    };
    const offOutput = client.on("agent.output", (p) => {
      if (p.id !== id) return;
      const item = { data: fromBase64(p.data) };
      if (queue) queue.push(item);
      else apply(item);
    });
    const offExit = client.on("agent.exit", (p) => {
      if (p.id !== id) return;
      const item = { exit: p.code };
      if (queue) queue.push(item);
      else apply(item);
    });

    const send = (bytes: Uint8Array) => {
      if (replaying || exited) return;
      client.call("agent.input", { id, data: toBase64(bytes) }).catch(() => {});
    };
    const onData = term.onData((text) => send(utf8(text)));
    const onBinary = term.onBinary((text) => send(latin1(text)));

    let sent = { cols: 0, rows: 0 };
    const fitNow = () => {
      if (disposed || element.clientWidth === 0 || element.clientHeight === 0) {
        return; // Hidden tab: nothing to measure.
      }
      fit.fit();
      if (exited || (term.cols === sent.cols && term.rows === sent.rows)) {
        return;
      }
      sent = { cols: term.cols, rows: term.rows };
      client.call("agent.resize", { id, ...sent }).catch(() => {});
    };
    fitRef.current = fitNow;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const observer = new ResizeObserver(() => {
      clearTimeout(timer);
      timer = setTimeout(fitNow, RESIZE_DEBOUNCE_MS);
    });
    observer.observe(element);

    client.call("agent.attach", { id }).then(
      (result) => {
        if (disposed) return;
        term.write(fromBase64(result.scrollback), () => {
          replaying = false;
        });
        const held = queue ?? [];
        queue = null;
        if (result.info.status.state === "exited") {
          showExit(result.info.status.code);
        }
        held.forEach(apply);
        fitNow();
        term.focus();
      },
      (error: Error) => {
        queue = null;
        term.write(`\x1b[31mcannot attach: ${error.message}\x1b[0m\r\n`);
      },
    );

    return () => {
      disposed = true;
      offTheme();
      clearTimeout(timer);
      observer.disconnect();
      offOutput();
      offExit();
      onData.dispose();
      onBinary.dispose();
      client.call("agent.detach", { id }).catch(() => {});
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
    };
  }, [client, id]);

  useEffect(() => {
    if (visible) {
      fitRef.current?.();
      termRef.current?.focus();
    }
  }, [visible]);

  return (
    <div
      className="agent-terminal"
      ref={container}
      style={{ display: visible ? "block" : "none" }}
    />
  );
}
