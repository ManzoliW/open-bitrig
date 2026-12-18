// Pair a Mac: pick it among the nodes rigd found on the network (or type its
// address), enter the one-time code `rig pair` printed on it, and call
// `node.add`. The workstation's rigd dials the Mac, checks its certificate
// against the code and claims a token (docs/decisions/004-pairing-and-sync.md).

import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { FormEvent } from "react";
import { Laptop, LoaderCircle, X } from "lucide-react";
import { Button } from "../../components/ui/button";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { Input } from "../../components/ui/input";
import { useWorkspace } from "../../shell/store";
import { formatCode, isCompleteCode, matchDiscovered, parsePairText } from "./pairing";
import "./onboarding.css";

export function PairDialog() {
  const ws = useWorkspace();
  const ref = useRef<HTMLDialogElement>(null);
  const open = ws.pairing !== null;

  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    if (!open && dialog.open) dialog.close();
  }, [open]);

  // In <body>, so nothing it is declared in (the status bar) styles it.
  return createPortal(
    <dialog
      ref={ref}
      className="pair-dialog"
      aria-labelledby="pair-title"
      onClose={ws.closePairing}
      onClick={(e) => {
        // A click on the backdrop lands on the dialog itself.
        if (e.target === e.currentTarget) ws.closePairing();
      }}
    >
      {open && <PairForm initialHost={ws.pairing ?? ""} />}
    </dialog>,
    document.body,
  );
}

function PairForm({ initialHost }: { initialHost: string }) {
  const ws = useWorkspace();
  const found = ws.nodes?.discovered.filter((d) => !d.paired) ?? [];
  const [host, setHost] = useState(initialHost);
  const [port, setPort] = useState<number | undefined>(
    () => found.find((d) => d.host === initialHost || d.name === initialHost)?.port,
  );
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const codeInput = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (initialHost) codeInput.current?.focus();
  }, [initialHost]);

  const match = matchDiscovered(code, found);
  // A code names its Mac: pick it when the list has it and nothing is typed.
  useEffect(() => {
    if (match && !host) {
      setHost(match.host);
      setPort(match.port);
    }
  }, [match, host]);

  const choose = (h: string, p?: number) => {
    setHost(h);
    setPort(p);
    setError(null);
    codeInput.current?.focus();
  };

  const onCodeChange = (text: string) => {
    const parsed = parsePairText(text);
    if (parsed.host) {
      // The whole `rig node add host CODE` line was pasted.
      setHost(parsed.host);
      setPort(parsed.port);
    }
    setCode(parsed.code ?? formatCode(text));
    setError(null);
  };

  const ready = host.trim() !== "" && isCompleteCode(code) && !busy;

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!ready) return;
    setBusy(true);
    setError(null);
    const failure = await ws.pairNode(host.trim(), code, port);
    setBusy(false);
    if (failure) setError(failure);
    else ws.closePairing();
  };

  return (
    <form className="pair-form" onSubmit={(e) => void submit(e)}>
      <header className="pair-head">
        <h2 id="pair-title">Pair a Mac</h2>
        <IconTooltip label="Close"><Button type="button" variant="ghost" size="icon-sm" aria-label="Close" onClick={ws.closePairing}>
          <X aria-hidden="true" />
        </Button></IconTooltip>
      </header>
      <p className="muted">
        The Mac builds and runs the iOS apps you code here. On the Mac, with Xcode installed, run{" "}
        <code>rig pair</code>: it prints a one-time code, valid for 10 minutes.
      </p>

      <fieldset className="pair-found">
        <legend>Macs on this network</legend>
        {found.length === 0 ? (
          <p className="pair-searching muted small">
            <LoaderCircle size={13} className="spin" aria-hidden />
            Looking for Macs running rigd… You can also type its address below.
          </p>
        ) : (
          <ul>
            {found.map((d) => {
              const selected = d.host === host || d.name === host;
              return (
                <li key={`${d.name}-${d.host}`}>
                  <button
                    type="button"
                    className={`pair-node ${selected ? "selected" : ""}`}
                    aria-pressed={selected}
                    onClick={() => choose(d.host, d.port)}
                  >
                    <Laptop size={15} aria-hidden />
                    <span className="pair-node-name">{d.name}</span>
                    <span className="muted small">
                      {d.host}:{d.port}
                    </span>
                    {match === d && <span className="pair-match small">matches the code</span>}
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </fieldset>

      <label className="pair-field">
        Mac address
        <Input
          value={host}
          placeholder="mac-rig.local or 192.168.1.20"
          onChange={(e) => {
            setHost(e.target.value);
            setPort(undefined);
            setError(null);
          }}
          spellCheck={false}
          autoFocus={!initialHost}
        />
      </label>
      <label className="pair-field">
        Pairing code
        <Input
          ref={codeInput}
          className="pair-code"
          value={code}
          placeholder="ABCD-EFGH-IJKL-MNOP"
          onChange={(e) => onCodeChange(e.target.value)}
          spellCheck={false}
          autoComplete="off"
        />
      </label>

      {error && (
        <p className="pair-error" role="alert">
          {error}
        </p>
      )}

      <footer className="pair-actions">
        <Button type="button" variant="ghost" size="sm" onClick={ws.closePairing}>
          Cancel
        </Button>
        <Button type="submit" size="sm" disabled={!ready}>
          {busy ? "Pairing…" : "Pair"}
        </Button>
      </footer>
    </form>
  );
}
