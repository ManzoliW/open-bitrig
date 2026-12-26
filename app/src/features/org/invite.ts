// Invite codes (`rig1.` + base64url JSON, see crates/rig-core/src/hub/code.rs)
// and using one from a browser (docs/decisions/025-hub-and-organizations.md).

import type { InviteClaimed } from "../../proto/InviteClaimed";
import type { InviteClaimParams } from "../../proto/InviteClaimParams";

export type Invite = { secret: string; url: string };

/** What a browser needs from a code, or null if the text is not one. */
export function readInvite(text: string): Invite | null {
  const body = /^#?rig1\.([A-Za-z0-9_-]{1,4096})$/.exec(text.trim())?.[1];
  if (!body) return null;
  try {
    const bytes = Uint8Array.from(atob(body.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
    const code = JSON.parse(new TextDecoder().decode(bytes));
    if (code?.v !== 1 || typeof code.secret !== "string" || typeof code.url !== "string") return null;
    return { secret: code.secret, url: code.url };
  } catch {
    return null;
  }
}

/** Trades the invite for a member token. The socket serves this one call. */
export function claimInvite(rpcUrl: string, secret: string, name: string): Promise<InviteClaimed> {
  return new Promise((resolve, reject) => {
    const socket = new WebSocket(rpcUrl);
    const params: InviteClaimParams = { secret, name };
    socket.onopen = () =>
      socket.send(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "invite.claim", params }));
    socket.onmessage = (event) => {
      const reply = JSON.parse(String(event.data));
      if (reply.result) resolve(reply.result);
      else reject(new Error(claimError(reply.error)));
      socket.close();
    };
    socket.onclose = () => reject(new Error("The hub closed the connection. Try again."));
  });
}

/** The hub gives one answer for every invite that does not work. */
export function claimError(error: { code: number; message: string } | undefined): string {
  if (error?.code === -32001)
    return "This invite does not work: it was used, revoked or has expired. Ask for a new one.";
  return error?.message ?? "The hub refused the invite.";
}
