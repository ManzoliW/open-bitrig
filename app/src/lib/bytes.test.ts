import { describe, expect, it } from "vitest";
import { fromBase64, latin1, toBase64, utf8 } from "./bytes";

describe("bytes", () => {
  it("round-trips every byte value through base64", () => {
    const all = Uint8Array.from({ length: 256 }, (_, i) => i);
    expect(fromBase64(toBase64(all))).toEqual(all);
  });

  it("handles large buffers", () => {
    const big = new Uint8Array(200_000).fill(0x41);
    expect(fromBase64(toBase64(big)).length).toBe(200_000);
  });

  it("encodes typed text as UTF-8 and binary strings byte for byte", () => {
    expect(Array.from(utf8("é❯"))).toEqual([0xc3, 0xa9, 0xe2, 0x9d, 0xaf]);
    expect(Array.from(latin1("\x1b[M \xff"))).toEqual([0x1b, 0x5b, 0x4d, 0x20, 0xff]);
  });
});
