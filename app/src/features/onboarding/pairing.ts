// Pairing codes as people type or paste them. The format is rig-core's
// (crates/rig-core/src/pairing.rs): 16 base32 characters, `XXXX-XXXX-XXXX-XXXX`;
// the last 8 are the first 40 bits of the node's certificate fingerprint.

import type { DiscoveredNode } from "../../proto/DiscoveredNode";

const ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/** Upper case, only code characters, dashes every 4: `abcd efgh` → `ABCD-EFGH`. */
export function formatCode(text: string): string {
  const clean = text
    .toUpperCase()
    .replace(/[^A-Z0-9]/g, "")
    .slice(0, 16);
  return clean.match(/.{1,4}/g)?.join("-") ?? "";
}

/** Whether a code has its 16 base32 characters. */
export function isCompleteCode(code: string): boolean {
  const clean = code.toUpperCase().replace(/[-\s]/g, "");
  return clean.length === 16 && [...clean].every((c) => ALPHABET.includes(c));
}

/** The fingerprint start a complete code carries, as 10 lowercase hex characters. */
export function codeFingerprint(code: string): string | null {
  if (!isCompleteCode(code)) return null;
  const half = code.toUpperCase().replace(/[-\s]/g, "").slice(8);
  let n = 0n;
  for (const c of half) n = (n << 5n) | BigInt(ALPHABET.indexOf(c));
  return n.toString(16).padStart(10, "0");
}

export type PairInput = { host?: string; code?: string; port?: number };

/**
 * Reads what `rig pair` printed, pasted whole or in part:
 * `rig node add mac-rig.local ABCD-EFGH-IJKL-MNOP --port 7422`, or a code alone.
 */
export function parsePairText(text: string): PairInput {
  const words = text.trim().split(/\s+/).filter(Boolean);
  const out: PairInput = {};
  for (let i = 0; i < words.length; i++) {
    const word = words[i];
    if (word === "--port" && words[i + 1]) {
      const port = Number(words[++i]);
      if (Number.isInteger(port) && port > 0 && port < 65536) out.port = port;
    } else if (/^[A-Za-z2-7]{4}(-[A-Za-z2-7]{4}){3}$/.test(word)) {
      out.code = formatCode(word);
    } else if (!["rig", "node", "add"].includes(word) && /[.:]/.test(word)) {
      out.host = word;
    }
  }
  if (!out.code && isCompleteCode(text)) out.code = formatCode(text);
  return out;
}

/** The node on the network whose fingerprint the code names, if any. */
export function matchDiscovered(code: string, found: DiscoveredNode[]): DiscoveredNode | null {
  const fp = codeFingerprint(code);
  if (!fp) return null;
  return (
    found.find(
      (d) =>
        d.fingerprint_prefix.length > 0 &&
        (fp.startsWith(d.fingerprint_prefix.toLowerCase()) ||
          d.fingerprint_prefix.toLowerCase().startsWith(fp)),
    ) ?? null
  );
}
