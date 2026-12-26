// One line at the bottom: this machine, the paired build nodes and the ones
// found on the network. Clicking one opens its details and actions.

import { Suspense, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { createPortal } from "react-dom";
import { formatUptime, targetName } from "../../lib/targets";
import { useWorkspace } from "../../shell/store";
import type { DiscoveredNode } from "../../proto/DiscoveredNode";
import type { NodeInfo } from "../../proto/NodeInfo";
import type { PairedNode } from "../../proto/PairedNode";
import { PairDialog } from "../../shell/lazy";
import { linkText } from "./nodes";
import { Agents, NotificationOffer } from "./Attention";
// Packaging (decision 011): the app update notice.
import { UpdateNotice } from "../desktop/DesktopItems";
import "./statusbar.css";

/** Which item's details are open. */
type Open = { kind: "self" } | { kind: "paired"; name: string } | { kind: "found"; name: string };

export function StatusBar() {
  const { node, nodeStartedAt, nodes, openPairing, pairing, org, setOrgOpen } = useWorkspace();
  // The pair dialog is loaded the first time it opens, then stays mounted.
  const [pairLoaded, setPairLoaded] = useState(false);
  if (pairing !== null && !pairLoaded) setPairLoaded(true);
  const [open, setOpen] = useState<Open | null>(null);
  const [anchor, setAnchor] = useState<DOMRect | null>(null);
  const unpaired = nodes?.discovered.filter((d) => !d.paired) ?? [];

  const toggle = (which: Open, el: HTMLElement) => {
    const same = open && JSON.stringify(open) === JSON.stringify(which);
    setOpen(same ? null : which);
    setAnchor(same ? null : el.getBoundingClientRect());
  };
  const close = () => setOpen(null);
  const pair = (host?: string) => {
    close();
    openPairing(host);
  };

  const paired = open?.kind === "paired" ? nodes?.paired.find((p) => p.name === open.name) : undefined;
  const found = open?.kind === "found" ? unpaired.find((d) => d.name === open.name) : undefined;

  return (
    <footer className="statusbar">
      <button
        type="button"
        className={`status-item status-btn ${open?.kind === "self" ? "open" : ""}`}
        aria-expanded={open?.kind === "self"}
        onClick={(e) => toggle({ kind: "self" }, e.currentTarget)}
      >
        <span className="dot running" />
        {node ? node.name : "…"}
        <span className="muted">this machine</span>
      </button>
      {nodes?.paired.map((p) => (
        <button
          type="button"
          className={`status-item status-btn ${open?.kind === "paired" && open.name === p.name ? "open" : ""}`}
          key={p.name}
          aria-expanded={open?.kind === "paired" && open.name === p.name}
          title={linkText(p.link)}
          onClick={(e) => toggle({ kind: "paired", name: p.name }, e.currentTarget)}
        >
          <span className={`dot link-${p.link.state}`} />
          {p.name}
          <span className="muted">build node</span>
        </button>
      ))}
      {nodes && nodes.paired.length === 0 && node?.os !== "macos" && (
        <button type="button" className="status-item status-btn muted" onClick={() => openPairing()}>
          <span className="dot exited" />
          No Mac paired: <span className="status-link">Pair a Mac…</span>
        </button>
      )}
      {unpaired.map((d) => (
        <button
          type="button"
          className="status-item status-btn muted"
          key={d.name}
          aria-expanded={open?.kind === "found" && open.name === d.name}
          onClick={(e) => toggle({ kind: "found", name: d.name }, e.currentTarget)}
        >
          Found: {d.name}
        </button>
      ))}
      <span className="spacer" />
      {org && (
        <button type="button" className="status-item status-btn" onClick={() => setOrgOpen(true)}>
          {org.org}
          <span className="muted">members and machines</span>
        </button>
      )}
      <Agents />
      <NotificationOffer />
      <UpdateNotice />
      {node && <span className="status-item muted">rigd {node.version}</span>}

      {open && anchor && (
        <Popover anchor={anchor} onClose={close}>
          {open.kind === "self" && node && (
            <SelfDetails
              node={node}
              startedAt={nodeStartedAt}
              onPair={nodes?.paired.length ? undefined : () => pair()}
            />
          )}
          {paired && <PairedDetails node={paired} onDone={close} />}
          {found && <FoundDetails node={found} onPair={() => pair(found.host)} />}
          {open.kind !== "self" && !paired && !found && <p className="muted">This node is gone.</p>}
        </Popover>
      )}
      {pairLoaded && (
        <Suspense fallback={null}>
          <PairDialog />
        </Suspense>
      )}
    </footer>
  );
}

function Popover({ anchor, onClose, children }: { anchor: DOMRect; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const [left, setLeft] = useState(anchor.left);

  // Keep it inside the window.
  useLayoutEffect(() => {
    const width = ref.current?.offsetWidth ?? 0;
    setLeft(Math.max(8, Math.min(anchor.left, window.innerWidth - width - 8)));
  }, [anchor]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    const onDown = (e: PointerEvent) => {
      const target = e.target as Node;
      if (ref.current?.contains(target)) return;
      // A click on a status item toggles it itself.
      if ((target as Element).closest?.(".status-btn")) return;
      onClose();
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("pointerdown", onDown);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("pointerdown", onDown);
    };
  }, [onClose]);

  return createPortal(
    <div
      ref={ref}
      className="node-pop"
      role="dialog"
      aria-label="Node details"
      style={{ left, bottom: window.innerHeight - anchor.top + 6 }}
    >
      {children}
    </div>,
    document.body,
  );
}

function Rows({ rows }: { rows: [string, ReactNode][] }) {
  return (
    <dl className="node-rows">
      {rows.map(([k, v]) => (
        <div key={k}>
          <dt>{k}</dt>
          <dd>{v}</dd>
        </div>
      ))}
    </dl>
  );
}

function targetsText(info: NodeInfo): string {
  return info.targets.length ? info.targets.map(targetName).join(", ") : "none";
}

function SelfDetails({
  node,
  startedAt,
  onPair,
}: {
  node: NodeInfo;
  /** From one `node.info`: the uptime is counted here, not polled. */
  startedAt: number | null;
  onPair?: () => void;
}) {
  return (
    <>
      <header className="node-pop-head">
        <span className="dot running" />
        <strong>{node.name}</strong>
        <span className="muted">this machine</span>
      </header>
      <Rows
        rows={[
          ["System", `${node.os}/${node.arch}`],
          ["rigd", `${node.version} · protocol ${node.protocol_version}`],
          ["Runs", targetsText(node)],
          ["Up", formatUptime(startedAt === null ? node.uptime_ms : Date.now() - startedAt)],
        ]}
      />
      {onPair && node.os !== "macos" && (
        <footer className="node-pop-actions">
          <button type="button" className="primary" onClick={onPair}>
            Pair a Mac…
          </button>
        </footer>
      )}
    </>
  );
}

function PairedDetails({ node, onDone }: { node: PairedNode; onDone: () => void }) {
  const { removeNode } = useWorkspace();
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const link = node.link;
  const info = link.state === "connected" ? link.info : null;
  return (
    <>
      <header className="node-pop-head">
        <span className={`dot link-${link.state}`} />
        <strong>{node.name}</strong>
        <span className="muted">build node · {linkText(link)}</span>
      </header>
      <Rows
        rows={[
          ...(info ? ([["System", `${info.os}/${info.arch} · rigd ${info.version}`]] as [string, ReactNode][]) : []),
          node.machine ? ["Owner", node.machine.owner.name] : ["Address", `${node.host}:${node.port}`],
          ...(info
            ? ([
                ["Runs", targetsText(info)],
                // A machine tells the hub about itself when it connects.
                ...(node.machine ? [] : [["Up", formatUptime(info.uptime_ms)]]),
              ] as [string, ReactNode][])
            : []),
          node.machine
            ? ["Reached", "through the hub"]
            : ["Fingerprint", <code className="node-fp">{node.fingerprint}</code>],
        ]}
      />
      {/* A machine of the organization is removed in its own panel. */}
      {!node.machine && <footer className="node-pop-actions">
        {confirm ? (
          <>
            <span className="node-confirm">Forget {node.name}? You can pair it again later.</span>
            <button type="button" className="link quiet" onClick={() => setConfirm(false)}>
              Cancel
            </button>
            <button
              type="button"
              className="danger"
              disabled={busy}
              onClick={async () => {
                setBusy(true);
                await removeNode(node.name);
                setBusy(false);
                onDone();
              }}
            >
              {busy ? "Removing…" : "Remove"}
            </button>
          </>
        ) : (
          <button type="button" onClick={() => setConfirm(true)}>
            Remove node…
          </button>
        )}
      </footer>}
    </>
  );
}

function FoundDetails({ node, onPair }: { node: DiscoveredNode; onPair: () => void }) {
  return (
    <>
      <header className="node-pop-head">
        <span className="dot exited" />
        <strong>{node.name}</strong>
        <span className="muted">found on this network, not paired</span>
      </header>
      <Rows
        rows={[
          ["Address", `${node.host}:${node.port}`],
          ["Fingerprint", <code className="node-fp">{node.fingerprint_prefix}…</code>],
        ]}
      />
      <footer className="node-pop-actions">
        <button type="button" className="primary" onClick={onPair}>
          Pair…
        </button>
      </footer>
    </>
  );
}
