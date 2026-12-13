// Binary frames from rigd: a 16-byte header (version, kind, stream id,
// sequence; big-endian) and a payload. Same layout as rig-proto's frame.rs.

export const HEADER_LEN = 16;
export const FRAME_VERSION = 1;

export const FrameKind = { FileChunk: 1, SimFrame: 2 } as const;

export type Frame = {
  kind: number;
  stream: number;
  sequence: number;
  payload: Uint8Array<ArrayBuffer>;
};

/** The frame in `data`, or `null` if it is not one this UI can read. */
export function decodeFrame(data: ArrayBuffer): Frame | null {
  if (data.byteLength < HEADER_LEN) return null;
  const view = new DataView(data);
  if (view.getUint8(0) !== FRAME_VERSION || view.getUint16(2) !== 0) return null;
  return {
    kind: view.getUint8(1),
    stream: view.getUint32(4),
    // Sequences stay far below 2^53.
    sequence: Number(view.getBigUint64(8)),
    payload: new Uint8Array(data, HEADER_LEN),
  };
}

const PNG_MAGIC = [0x89, 0x50, 0x4e, 0x47];

/**
 * The image type of a screen frame, from its first bytes: iOS simulators
 * send JPEG frames (FF D8), Android devices PNG ones (89 50 4E 47).
 */
export function imageType(payload: Uint8Array): "image/png" | "image/jpeg" {
  return PNG_MAGIC.every((byte, i) => payload[i] === byte) ? "image/png" : "image/jpeg";
}
