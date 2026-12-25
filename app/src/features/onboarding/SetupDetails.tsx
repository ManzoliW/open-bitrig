import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Bell, Check, ExternalLink, FolderClosed, GitBranch, Hammer, Network, RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { Spinner } from "@/components/ui/spinner";
import { ProviderIcon } from "../agents/ProviderIcon";
import { useNotificationsEnabled } from "../agents/desktopNotify";
import { openGuide, providers, type Provider } from "../providers/detection";
import type { useSetupChecks } from "./useSetupChecks";

type Checks = ReturnType<typeof useSetupChecks>;

export function Recheck({ check }: { check: Checks["tools"] | Checks["agents"] }) {
  const pending = check.result === undefined;
  return (
    <Button variant="ghost" size="sm" disabled={pending} onClick={check.refresh}>
      {pending ? <Spinner aria-hidden /> : <RefreshCw aria-hidden />}
      {pending ? "Checking…" : "Check again"}
    </Button>
  );
}

const tools = [
  { id: "git", name: "Git", Icon: GitBranch, detail: "Required for projects and separate agent branches." },
  { id: "xcode", name: "Xcode", Icon: Hammer, detail: "Needed on the paired Mac for Apple builds and simulators." },
] as const;

const permissions = [
  { pane: "files", name: "Files & Folders", Icon: FolderClosed, detail: "Allow access when you open a protected project folder." },
  { pane: "network", name: "Local Network", Icon: Network, detail: "Only for connecting to a build Mac on your network." },
  { pane: "notifications", name: "Notifications", Icon: Bell },
] as const;

export function MacDetails({ result }: Pick<Checks["tools"], "result">) {
  const notifications = useNotificationsEnabled();
  const [error, setError] = useState("");
  const [hint, setHint] = useState("");
  async function openSettings(pane: typeof permissions[number]["pane"]) {
    setError("");
    setHint("");
    try {
      await invoke("open_mac_settings", { pane });
      setHint({
        files: "After reviewing Files & Folders, reopen your project to test access.",
        network: "In Privacy & Security, choose Local Network. Then retry pairing your Mac.",
        notifications: "Check Notifications in System Settings. App alerts are managed in OpenBitRig settings.",
      }[pane]);
    } catch {
      setError("Couldn’t open System Settings. Open it from the Apple menu to review access.");
    }
  }
  return (
    <>
      <div className="setup-list" role="status" aria-label="Developer tools">
        {tools.map(({ id, name, Icon, detail }) => {
          const found = result?.[id];
          return (
            <div className="setup-row" key={id}>
              <Icon size={18} aria-hidden />
              <div><strong>{name}</strong><p>{detail}</p></div>
              {result === undefined ? <Spinner /> : found ? (
                <span className="setup-found"><Check size={14} aria-hidden />Detected</span>
              ) : (
                <Button variant="outline" size="sm" aria-label={`${name} ${found === false ? "not detected" : "unknown"}. Open guide`} onClick={() => {
                  setError("");
                  void openGuide(id).catch(() => setError(`Couldn’t open the ${name} guide. Try again.`));
                }}>
                  {found === false ? "Not detected" : "Unknown"} · Guide <ExternalLink aria-hidden />
                </Button>
              )}
            </div>
          );
        })}
      </div>
      {result === null && <p role="alert">Couldn’t check developer tools. Try again or continue.</p>}
      <div className="setup-subhead">
        <h3>macOS permissions</h3>
        <p role="status">{hint || "macOS asks when needed. If you denied access, review it in System Settings."}</p>
      </div>
      <div className="setup-list">
        {permissions.map(item => (
          <div key={item.pane} className="setup-row">
            <item.Icon size={18} aria-hidden />
            <div>
              <strong>{item.name}</strong>
              <p>{item.pane === "notifications"
                ? notifications ? "Optional alerts when an agent needs your attention." : "Agent alerts are off in OpenBitRig settings."
                : item.detail}</p>
            </div>
            <Button variant="ghost" size="sm" aria-label={`Open ${item.name} settings`}
              title={item.pane === "network" ? "Privacy & Security → Local Network" : item.name}
              onClick={() => void openSettings(item.pane)}>
              Review <ExternalLink aria-hidden />
            </Button>
          </div>
        ))}
      </div>
      {error && <p role="alert">{error}</p>}
    </>
  );
}

export function AgentDetails({ result, selected, onSelect }: Pick<Checks["agents"], "result"> & {
  selected: Provider | null;
  onSelect: (value: Provider) => void;
}) {
  const [error, setError] = useState("");
  return (
    <>
      <RadioGroup className="setup-agents" aria-label="Default agent" value={selected ?? ""}
        onValueChange={value => onSelect(value as Provider)}>
        {providers.map(({ id, name }) => {
          const installed = result?.[id];
          const version = result?.[`${id}_version`];
          const status = result === undefined ? "Checking…" : result === null ? "Unknown"
            : !installed ? "Not detected" : version ? `Detected · ${version}` : "Detected · Version unknown";
          return (
            <div className="setup-agent" data-selected={selected === id} key={id}>
              <label>
                <RadioGroupItem value={id} disabled={!installed} aria-label={name} aria-describedby={`setup-${id}`} />
                <ProviderIcon provider={id} />
                <span id={`setup-${id}`}>
                  <strong>{name}</strong>
                  <span className="setup-caption">{id === "codex" ? "Chat in OpenBitRig" : "Work in a dedicated terminal"}</span>
                  <span className={installed ? "setup-found" : "setup-caption"} role="status">
                    {installed && <Check size={14} aria-hidden />}{status}
                  </span>
                </span>
              </label>
              <Button size="sm" variant="outline" aria-label={`Open ${name} guide`} onClick={() => {
                setError("");
                void openGuide(id).catch(() => setError(`Couldn’t open the ${name} guide. Try again.`));
              }}>
                {installed ? "Setup guide" : "Install guide"} <ExternalLink aria-hidden />
              </Button>
            </div>
          );
        })}
      </RadioGroup>
      {result === null && <p role="alert">Couldn’t check for agents. Try again or set one up later.</p>}
      {error && <p role="alert">{error}</p>}
      <p className="setup-note">
        {result?.claude && result.codex
          ? "Sign in later through Codex chat or the Claude Code terminal."
          : "Install an agent using its official guide, then check again. You’ll sign in when you use it. OpenBitRig never runs an installer."}
      </p>
    </>
  );
}
