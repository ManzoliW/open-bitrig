import { describe, expect, it } from "vitest";
import { decodeFrame, FrameKind, imageType } from "./frame";

describe("imageType", () => {
  it("tells PNG frames from JPEG ones", () => {
    expect(imageType(new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))).toBe(
      "image/png",
    );
    expect(imageType(new Uint8Array([0xff, 0xd8, 0xff, 0xe0]))).toBe("image/jpeg");
    expect(imageType(new Uint8Array([]))).toBe("image/jpeg");
  });
});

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
