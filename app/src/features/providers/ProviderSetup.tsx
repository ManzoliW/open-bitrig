import { useEffect, useRef, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { ExternalLink, RefreshCw, Settings2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from "@/components/ui/dialog";
import { findConnection } from "@/lib/connection";
import { RigClient } from "@/lib/rpc";
import { FeedbackSettings } from "./FeedbackSettings";

type Provider = "codex" | "claude";
type Availability = { codex: boolean; claude: boolean };
type Status = "checking" | "ready" | "error";

const providers: { id: Provider; name: string; url: string; description: string }[] = [
  { id: "codex", name: "Codex", url: "https://developers.openai.com/codex/cli/", description: "Chat here using your Codex account." },
  { id: "claude", name: "Claude Code", url: "https://code.claude.com/docs/en/setup", description: "Continue in a separate terminal using your Claude account." },
];

/** Check for the local CLIs without installing or starting either provider. */
export function ProviderSetup({ onRefresh }: { onRefresh?: () => void }) {
  const [open, setOpen] = useState(false);
  const [status, setStatus] = useState<Status>("checking");
  const [availability, setAvailability] = useState<Availability | null>(null);
  const [linkError, setLinkError] = useState(false);
  const request = useRef(0);

  async function check() {
    const current = ++request.current;
    setStatus("checking");
    let client: RigClient | undefined;
    try {
      const connection = await findConnection();
      if (!connection.token) throw new Error("No local connection");
      client = await RigClient.connect(connection.url, connection.token);
      const result = await client.call("provider.detect", null);
      if (!result || typeof result.codex !== "boolean" || typeof result.claude !== "boolean") throw new Error("Invalid provider status");
      if (current === request.current) { setAvailability(result); setStatus("ready"); }
    } catch {
      if (current === request.current) { setAvailability(null); setStatus("error"); }
    } finally {
      client?.close();
    }
  }

  useEffect(() => {
    if (open) void check();
    return () => { request.current++; };
  }, [open]);

  async function openGuide(provider: Provider, url: string) {
    setLinkError(false);
    try {
      if (isTauri()) await invoke("open_provider_guide", { provider });
      else window.open(url, "_blank", "noopener,noreferrer");
    } catch { setLinkError(true); }
  }

  return <Dialog open={open} onOpenChange={setOpen}>
    <DialogTrigger asChild><Button type="button" variant="ghost" size="sm"><Settings2 data-icon="inline-start" />Set up agents</Button></DialogTrigger>
    <DialogContent className="max-h-[calc(100vh-2rem)] overflow-y-auto">
      <DialogHeader>
        <DialogTitle>Set up your AI agents</DialogTitle>
        <DialogDescription>Install an agent and sign in with its provider. Models are supplied by your account, not installed with this app.</DialogDescription>
      </DialogHeader>
      <div className="flex flex-col gap-3">
        {providers.map(provider => <div key={provider.id} className="flex items-center justify-between gap-4 rounded-md border p-3">
          <div className="flex min-w-0 flex-col gap-1">
            <span className="text-sm font-medium">{provider.name}</span>
            <span className="text-xs text-muted-foreground">{provider.description}</span>
            <span className="text-xs text-muted-foreground" role="status">{status === "checking" ? "Checking installation…" : status === "error" ? "Installation status unavailable" : availability?.[provider.id] ? "Installed" : "Not detected"}</span>
          </div>
          <Button type="button" size="sm" variant="outline" onClick={() => void openGuide(provider.id, provider.url)}>{status === "ready" && !availability?.[provider.id] ? "Install" : "Setup guide"}<ExternalLink data-icon="inline-end" /></Button>
        </div>)}
      </div>
      <p className="text-xs text-muted-foreground">Detection checks the app's executable search paths; other installations may not appear. Installation does not confirm sign-in or model access.</p>
      <FeedbackSettings />
      {linkError && <p role="alert" className="text-sm text-destructive">Could not open the installation guide. Please try again.</p>}
      <div className="flex justify-end"><Button type="button" size="sm" variant="outline" disabled={status === "checking"} onClick={() => { void check(); onRefresh?.(); }}><RefreshCw data-icon="inline-start" />Check again</Button></div>
    </DialogContent>
  </Dialog>;
}
