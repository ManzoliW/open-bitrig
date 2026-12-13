import { describe, expect, it } from "vitest";
import { decodeFrame, FrameKind } from "./frame";

function frame(bytes: number[]): ArrayBuffer {
  return new Uint8Array(bytes).buffer;
}

describe("decodeFrame", () => {
  it("reads the header like rig-proto writes it", () => {
    // Version 1, SimFrame, stream 0x01020304, sequence 7, payload "jp".
    const f = decodeFrame(
      frame([1, 2, 0, 0, 1, 2, 3, 4, 0, 0, 0, 0, 0, 0, 0, 7, 0x6a, 0x70]),
    );
    expect(f).not.toBeNull();
    expect(f!.kind).toBe(FrameKind.SimFrame);
    expect(f!.stream).toBe(0x01020304);
    expect(f!.sequence).toBe(7);
    expect(Array.from(f!.payload)).toEqual([0x6a, 0x70]);
  });

  it("refuses short frames and other versions", () => {
    expect(decodeFrame(frame([1, 2, 0]))).toBeNull();
    expect(decodeFrame(frame([9, 2, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]))).toBeNull();
    expect(decodeFrame(frame([1, 2, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]))).toBeNull();
  });
});
