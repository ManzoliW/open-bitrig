// One line at the bottom: this machine and the paired build nodes.

import { formatUptime, targetName } from "../../lib/targets";
import { useWorkspace } from "../../shell/store";

export function StatusBar() {
  const { node, nodes } = useWorkspace();
  const unpaired = nodes?.discovered.filter((d) => !d.paired) ?? [];
  return (
    <footer className="statusbar">
      <span
        className="status-item"
        title={
          node
            ? `${node.os}/${node.arch} · rigd ${node.version} · up ${formatUptime(node.uptime_ms)}` +
              (node.targets.length ? `\nRuns: ${node.targets.map(targetName).join(", ")}` : "")
            : undefined
        }
      >
        <span className="dot running" />
        {node ? node.name : "…"}
        <span className="muted">this machine</span>
      </span>
      {nodes?.paired.map((paired) => {
        const link = paired.link;
        return (
          <span
            className="status-item"
            key={paired.name}
            title={
              link.state === "connected"
                ? `${link.info.os}/${link.info.arch} · ${paired.host}\nRuns: ${link.info.targets.map(targetName).join(", ")}\nfingerprint ${paired.fingerprint}`
                : link.state === "connecting"
                  ? "connecting…"
                  : `offline: ${link.error}`
            }
          >
            <span className={`dot ${link.state === "connected" ? "running" : "exited"}`} />
            {paired.name}
            <span className="muted">build node</span>
          </span>
        );
      })}
      {nodes && nodes.paired.length === 0 && (
        <span className="status-item muted">
          <span className="dot exited" />
          No Mac paired: run <code>rig pair</code> on the Mac, then <code>rig node add</code> here
        </span>
      )}
      {unpaired.map((found) => (
        <span className="status-item muted" key={found.name}>
          Found: {found.name} ({found.host})
        </span>
      ))}
      <span className="spacer" />
      {node && <span className="status-item muted">rigd {node.version}</span>}
    </footer>
  );
}
