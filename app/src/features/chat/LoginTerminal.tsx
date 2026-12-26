// The CLI's own sign-in, running on the hub.

import { useEffect, useRef, useState } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { fromBase64, toBase64, utf8 } from "../../lib/bytes";
import { errorText, type RigClient } from "../../lib/rpc";
import type { ChatLogin } from "../../proto/ChatLogin";
import type { ChatProvider } from "../../proto/ChatProvider";
import { FONT, terminalTheme } from "../agents/AgentTerminal";
import { signInLink } from "./sign-in-link";

type Props = {
  client: RigClient;
  provider: ChatProvider;
  onDone: (login: ChatLogin) => void;
  onFailed: (message: string) => void;
};

export function LoginTerminal({ client, provider, onDone, onFailed }: Props) {
  const container = useRef<HTMLDivElement>(null);
  const [link, setLink] = useState<string | null>(null);
  const tell = useRef({ onDone, onFailed });
  tell.current = { onDone, onFailed };

  useEffect(() => {
    const element = container.current;
    if (!element) return;
    const term = new Terminal({ cursorBlink: true, fontFamily: FONT, fontSize: 13, theme: terminalTheme() });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(element);
    fit.fit();
    term.focus();
    let over = false;
    const findLink = () => {
      const buffer = term.buffer.active;
      const lines = Array.from({ length: buffer.length }, (_, at) => buffer.getLine(at)).flatMap((line) => line ? [{ text: line.translateToString(true), wrapped: line.isWrapped }] : []);
      setLink(signInLink(lines));
    };
    const offs = [
      client.on("chat.login.output", (p) => { if (p.provider === provider && !over) term.write(fromBase64(p.data), findLink); }),
      client.on("chat.login.done", (p) => {
        if (p.provider !== provider || over) return;
        over = true;
        tell.current.onDone(p.login);
      }),
    ];
    const typed = term.onData((text) => {
      if (!over) client.call("chat.login.input", { data: toBase64(utf8(text)) }).catch(() => {});
    });
    // React's strict mode mounts twice: only the mount that stays starts it.
    const starting = setTimeout(() => {
      client.call("chat.login.start", { provider, cols: term.cols, rows: term.rows }).catch((e: unknown) => {
        if (over) return;
        over = true;
        tell.current.onFailed(errorText(e));
      });
    });
    return () => {
      over = true;
      clearTimeout(starting);
      offs.forEach((off) => off());
      typed.dispose();
      term.dispose();
    };
  }, [client, provider]);

  return (
    <>
      <div className="chat-login-terminal" ref={container} role="group" aria-label="Sign-in terminal" />
      {link && <a className="chat-login-link" href={link} target="_blank" rel="noreferrer noopener">Open {new URL(link).host}</a>}
    </>
  );
}
