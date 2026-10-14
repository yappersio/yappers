import { BridgeValidationRangeError } from "./commandErrors";
// The frame message between the webview and the screen share (T13, SS3): one `ArrayBuffer`
// holding a small binary header and the encoded frame behind it -- the raw body of
// `screen_share_push_frame` when the encoder hands a frame over, and one message of a watch's
// channel when the share hands a frame to the decoder. Frames never go through JSON. Mirrors
// `src-tauri/src/state/screen_share/frame.rs`, where the layout is documented too; this module
// holds no Tauri import, so the encode and decode workers may import it.
//
// 28 bytes, little-endian, then the payload:
//   0        version, 1
//   1        flags: bit 0 is the keyframe flag, the rest 0
//   2        codec: the wire registry's code, 2 for H.264 (Annex B), 3 for VP8
//   3        reserved, 0
//   4..12    share generation, a random u64
//   12..20   sequence, u64: counts the encoder's frames; a viewer's frame carries its wire sequence
//   20..28   capture timestamp in microseconds, u64

export const FRAME_HEADER_BYTES = 28;

const FRAME_HEADER_VERSION = 1;
const FLAG_KEYFRAME = 1;

/** The two video codecs a share carries, by the names the bridge uses. */
export const SCREEN_SHARE_CODECS = ["h264_annexb", "vp8"] as const;

export type ScreenShareCodec = (typeof SCREEN_SHARE_CODECS)[number];

const CODEC_CODES: Record<ScreenShareCodec, number> = { h264_annexb: 2, vp8: 3 };

export interface FrameHeader {
  keyframe: boolean;
  codec: ScreenShareCodec;
  /** The share's number: a random 64-bit value, so a bigint. */
  generation: bigint;
  /** Grows with every frame; may skip where the encoder dropped frames. */
  sequence: number;
  /** When the frame was captured, in microseconds. */
  timestampUs: number;
}

const U64_MAX = (1n << 64n) - 1n;

function safeBigInt(value: number, field: string): bigint {
  if (!Number.isSafeInteger(value) || value < 0) {
    throw new BridgeValidationRangeError(`${field} is not a non-negative safe integer`);
  }
  return BigInt(value);
}

/** Writes `header` into the first `FRAME_HEADER_BYTES` bytes of `view`. */
export function writeFrameHeader(view: DataView, header: FrameHeader): void {
  if (view.byteLength < FRAME_HEADER_BYTES) {
    throw new BridgeValidationRangeError("the buffer is too short for a frame header");
  }
  if (header.generation < 0n || header.generation > U64_MAX) {
    throw new BridgeValidationRangeError("generation is not a u64");
  }
  view.setUint8(0, FRAME_HEADER_VERSION);
  view.setUint8(1, header.keyframe ? FLAG_KEYFRAME : 0);
  view.setUint8(2, CODEC_CODES[header.codec]);
  view.setUint8(3, 0);
  view.setBigUint64(4, header.generation, true);
  view.setBigUint64(12, safeBigInt(header.sequence, "sequence"), true);
  view.setBigUint64(20, safeBigInt(header.timestampUs, "timestampUs"), true);
}

/** A frame message holding `payload` behind `header`. */
export function encodeFrameMessage(header: FrameHeader, payload: Uint8Array): ArrayBuffer {
  const message = new ArrayBuffer(FRAME_HEADER_BYTES + payload.byteLength);
  writeFrameHeader(new DataView(message), header);
  new Uint8Array(message, FRAME_HEADER_BYTES).set(payload);
  return message;
}

export interface FrameMessage {
  header: FrameHeader;
  /** Where the encoded frame starts in the message: always `FRAME_HEADER_BYTES`. */
  payloadOffset: number;
}

function codecOfCode(code: number): ScreenShareCodec | null {
  return SCREEN_SHARE_CODECS.find((codec) => CODEC_CODES[codec] === code) ?? null;
}

function safeNumber(value: bigint): number | null {
  return value <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(value) : null;
}

/** The header of a frame message, or `null` when `message` is no frame message. */
export function readFrameMessage(message: ArrayBuffer): FrameMessage | null {
  if (message.byteLength < FRAME_HEADER_BYTES) return null;
  const view = new DataView(message);
  const flags = view.getUint8(1);
  const codec = codecOfCode(view.getUint8(2));
  if (
    view.getUint8(0) !== FRAME_HEADER_VERSION ||
    (flags & ~FLAG_KEYFRAME) !== 0 ||
    view.getUint8(3) !== 0 ||
    codec === null
  ) {
    return null;
  }
  const sequence = safeNumber(view.getBigUint64(12, true));
  const timestampUs = safeNumber(view.getBigUint64(20, true));
  if (sequence === null || timestampUs === null) return null;
  return {
    header: {
      keyframe: (flags & FLAG_KEYFRAME) !== 0,
      codec,
      generation: view.getBigUint64(4, true),
      sequence,
      timestampUs,
    },
    payloadOffset: FRAME_HEADER_BYTES,
  };
}
