import { describe, expect, it } from "vitest";
import type { DiscoveredNode } from "../../proto/DiscoveredNode";
import { codeFingerprint, formatCode, isCompleteCode, matchDiscovered, parsePairText } from "./pairing";

// rig-core's test fingerprint starts a1b2c3d4e5; its base32 is UGZMHVHF.
const CODE = "ABCD-EFGH-UGZM-HVHF";

const found = (name: string, prefix: string): DiscoveredNode => ({
  name,
  host: `${name}.local`,
  port: 7421,
  fingerprint_prefix: prefix,
  paired: false,
});

describe("pairing codes", () => {
  it("formats as typed", () => {
    expect(formatCode("abcd efgh")).toBe("ABCD-EFGH");
    expect(formatCode("abcdefghijklmnopqrst")).toBe("ABCD-EFGH-IJKL-MNOP");
    expect(formatCode("ab")).toBe("AB");
    expect(formatCode("")).toBe("");
  });

  it("knows a complete code", () => {
    expect(isCompleteCode(CODE)).toBe(true);
    expect(isCompleteCode(CODE.toLowerCase().replace(/-/g, " "))).toBe(true);
    expect(isCompleteCode("ABCD-EFGH")).toBe(false);
    // 0, 1, 8 and 9 are not base32.
    expect(isCompleteCode("ABCD-EFGH-IJKL-MN01")).toBe(false);
  });

  it("reads the fingerprint half", () => {
    expect(codeFingerprint(CODE)).toBe("a1b2c3d4e5");
    expect(codeFingerprint("AAAA-AAAA-AAAA-AAAA")).toBe("0000000000");
    expect(codeFingerprint("AAAA-AAAA-7777-7777")).toBe("ffffffffff");
    expect(codeFingerprint("ABCD")).toBeNull();
  });

  it("reads a pasted `rig node add` line", () => {
    expect(parsePairText("rig node add mac-rig.local abcd-efgh-ugzm-hvhf --port 7422")).toEqual({
      host: "mac-rig.local",
      code: CODE,
      port: 7422,
    });
    expect(parsePairText("  ABCD-EFGH-UGZM-HVHF ")).toEqual({ code: CODE });
    expect(parsePairText("ABCDEFGHUGZMHVHF")).toEqual({ code: CODE });
    expect(parsePairText("ABCD-EF")).toEqual({});
  });

  it("finds the Mac a code names", () => {
    const list = [found("other", "0011223344"), found("mac", "a1b2c3d4e5")];
    expect(matchDiscovered(CODE, list)?.name).toBe("mac");
    // mDNS may carry a shorter prefix.
    expect(matchDiscovered(CODE, [found("short", "a1b2c3")])?.name).toBe("short");
    expect(matchDiscovered(CODE, [found("blank", "")])).toBeNull();
    expect(matchDiscovered("ABCD", list)).toBeNull();
  });
});
