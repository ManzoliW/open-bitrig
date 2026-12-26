import { invoke, isTauri } from "@tauri-apps/api/core";
import type { RigClient } from "@/lib/rpc";
import type { ProviderDetectResult } from "@/proto/ProviderDetectResult";

export const providers = [
  { id: "codex", name: "Codex", url: "https://developers.openai.com/codex/cli/", description: "Chat here using your Codex account." },
  { id: "claude", name: "Claude Code", url: "https://code.claude.com/docs/en/setup", description: "Continue in a separate terminal using your Claude account." },
] as const;

export type Provider = typeof providers[number]["id"];

export async function detectProviders(client: RigClient): Promise<ProviderDetectResult> {
  const result = await client.call("provider.detect", null);
  if (typeof result?.codex !== "boolean" || typeof result.claude !== "boolean") {
    throw new Error("Invalid provider status");
  }
  return result;
}

export async function openGuide(provider: Provider | "git" | "xcode") {
  if (isTauri()) return invoke<void>("open_provider_guide", { provider });
  const guide = providers.find(item => item.id === provider);
  if (guide) window.open(guide.url, "_blank", "noopener,noreferrer");
}
