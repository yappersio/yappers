import { BridgeValidationRangeError } from "./commandErrors";
// The frame message between the webview and the screen share (T13, SS3): one `ArrayBuffer`
// holding a small binary header and the encoded frame behind it -- a record of a pushed batch, and
// one record of a frames-channel batch when the share hands a frame to the decoder. Frames never go
// through JSON. Mirrors `src-tauri/src/state/screen_share/frame.rs`, where the layout is documented
// too; this module holds no Tauri import, so the encode and decode workers may import it.
//
// 40 bytes, little-endian, then the payload:
//   0        version, 1
//   1        flags: bit 0 is the keyframe flag, the rest 0
//   2        codec: the wire registry's code, 2 for H.264 (Annex B), 3 for VP8
//   3        track: 1 camera, 2 screen
//   4        encoding: 0 main, 1 low
//   5        temporal id
//   6..8     reserved, 0
//   8..16    share generation, a random u64
//   16..24   sequence, u64: counts the encoder's frames; a viewer's frame carries its wire sequence
//   24..32   capture timestamp in microseconds, u64
//   32..40   capture Unix time in microseconds, u64: 0 in a pushed frame, the publisher's stamp in
//            a viewer's frame

export const FRAME_HEADER_BYTES = 40;

const FRAME_HEADER_VERSION = 1;
const FLAG_KEYFRAME = 1;

/** The two video codecs a share carries, by the names the bridge uses. */
export const SCREEN_SHARE_CODECS = ["h264_annexb", "vp8"] as const;

export type ScreenShareCodec = (typeof SCREEN_SHARE_CODECS)[number];

/** The two tracks a publication can run on. */
export const MEDIA_TRACKS = ["camera", "screen"] as const;
export type MediaTrack = (typeof MEDIA_TRACKS)[number];

const CODEC_CODES: Record<ScreenShareCodec, number> = { h264_annexb: 2, vp8: 3 };
const TRACK_CODES: Record<MediaTrack, number> = { camera: 1, screen: 2 };
const MAX_FRAME_ENCODINGS = 2;

export interface FrameHeader {
  keyframe: boolean;
  codec: ScreenShareCodec;
  track: MediaTrack;
  /** `0` main, `1` a camera's low encoding. */
  encoding: number;
  /** This frame's temporal layer inside its encoding. */
  temporal: number;
  /** The share's number: a random 64-bit value, so a bigint. */
  generation: bigint;
  /** Grows with every frame; may skip where the encoder dropped frames. */
  sequence: number;
  /** When the frame was captured, in microseconds. */
  timestampUs: number;
  /** The publisher's own clock, in Unix microseconds; 0 in a pushed frame. */
  captureUnixUs: number;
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
  if (!Number.isInteger(header.encoding) || header.encoding < 0 || header.encoding >= MAX_FRAME_ENCODINGS) {
    throw new BridgeValidationRangeError("encoding is not one of the frame encodings");
  }
  if (!Number.isInteger(header.temporal) || header.temporal < 0 || header.temporal > 255) {
    throw new BridgeValidationRangeError("temporal is not a byte");
  }
  view.setUint8(0, FRAME_HEADER_VERSION);
  view.setUint8(1, header.keyframe ? FLAG_KEYFRAME : 0);
  view.setUint8(2, CODEC_CODES[header.codec]);
  view.setUint8(3, TRACK_CODES[header.track]);
  view.setUint8(4, header.encoding);
  view.setUint8(5, header.temporal);
  view.setUint8(6, 0);
  view.setUint8(7, 0);
  view.setBigUint64(8, header.generation, true);
  view.setBigUint64(16, safeBigInt(header.sequence, "sequence"), true);
  view.setBigUint64(24, safeBigInt(header.timestampUs, "timestampUs"), true);
  view.setBigUint64(32, safeBigInt(header.captureUnixUs, "captureUnixUs"), true);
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

function trackOfCode(code: number): MediaTrack | null {
  return MEDIA_TRACKS.find((track) => TRACK_CODES[track] === code) ?? null;
}

function safeNumber(value: bigint): number | null {
  return value <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(value) : null;
}

/**
 * The header of a frame message, or `null` when `message` is no frame message. `offset` and
 * `length` select one record of a batch, so a batch is read without copying its frames.
 */
export function readFrameMessage(
  message: ArrayBuffer,
  offset = 0,
  length = message.byteLength - offset,
): FrameMessage | null {
  if (offset < 0 || length < FRAME_HEADER_BYTES || offset + length > message.byteLength) return null;
  const view = new DataView(message, offset, length);
  const flags = view.getUint8(1);
  const codec = codecOfCode(view.getUint8(2));
  const track = trackOfCode(view.getUint8(3));
  if (
    view.getUint8(0) !== FRAME_HEADER_VERSION ||
    (flags & ~FLAG_KEYFRAME) !== 0 ||
    view.getUint8(6) !== 0 ||
    view.getUint8(7) !== 0 ||
    codec === null ||
    track === null ||
    view.getUint8(4) >= MAX_FRAME_ENCODINGS
  ) {
    return null;
  }
  const sequence = safeNumber(view.getBigUint64(16, true));
  const timestampUs = safeNumber(view.getBigUint64(24, true));
  const captureUnixUs = safeNumber(view.getBigUint64(32, true));
  if (sequence === null || timestampUs === null || captureUnixUs === null) return null;
  return {
    header: {
      keyframe: (flags & FLAG_KEYFRAME) !== 0,
      codec,
      track,
      encoding: view.getUint8(4),
      temporal: view.getUint8(5),
      generation: view.getBigUint64(8, true),
      sequence,
      timestampUs,
      captureUnixUs,
    },
    payloadOffset: FRAME_HEADER_BYTES,
  };
}

// -- Batches -----------------------------------------------------------------------------------

/** The bytes before a batch's first record. */
export const FRAME_BATCH_HEADER_BYTES = 8;
/** How many records one viewer batch may carry: the host mux closes at this bound. */
export const MAX_FRAME_BATCH_RECORDS = 32;
/** The longest viewer batch this build accepts: the host mux closes at this bound. */
export const FRAME_BATCH_MAX_BYTES = FRAME_BATCH_HEADER_BYTES + 8 * 1_024 * 1_024;
/** How many records one pushed batch may carry: the host's push parser accepts this bound. */
export const MAX_PUSH_BATCH_RECORDS = 4;
/** The longest pushed batch this build writes: mirrors the host's push parser. */
export const PUSH_BATCH_MAX_BYTES =
  FRAME_BATCH_HEADER_BYTES + MAX_PUSH_BATCH_RECORDS * (8 + FRAME_HEADER_BYTES + 2 * 1_024 * 1_024);

const FRAME_BATCH_VERSION = 1;

/** One frame of a batch, and where it sits in the batch's buffer. */
export interface FrameBatchRecord {
  subscription: number;
  /** The record's first byte, its record header included. */
  recordOffset: number;
  /** Where the frame message starts. */
  messageOffset: number;
  messageLength: number;
}

export interface FrameBatch {
  number: number;
  records: FrameBatchRecord[];
}

/**
 * The batch in `message`, or `null` when it is malformed or past its bound. A bad record refuses
 * the whole batch, as the host refuses a pushed one.
 */
export function readFrameBatch(message: ArrayBuffer): FrameBatch | null {
  if (message.byteLength < FRAME_BATCH_HEADER_BYTES || message.byteLength > FRAME_BATCH_MAX_BYTES) {
    return null;
  }
  const view = new DataView(message);
  if (view.getUint8(0) !== FRAME_BATCH_VERSION) return null;
  if (view.getUint8(1) !== 0 || view.getUint8(2) !== 0 || view.getUint8(3) !== 0) return null;
  const number = view.getUint32(4, true);
  const records: FrameBatchRecord[] = [];
  let at = FRAME_BATCH_HEADER_BYTES;
  while (at < message.byteLength) {
    if (records.length >= MAX_FRAME_BATCH_RECORDS || at + 8 > message.byteLength) return null;
    const subscription = view.getUint32(at, true);
    const length = view.getUint32(at + 4, true);
    const messageOffset = at + 8;
    if (length < FRAME_HEADER_BYTES || messageOffset + length > message.byteLength) return null;
    records.push({ subscription, recordOffset: at, messageOffset, messageLength: length });
    at = messageOffset + length;
  }
  return { number, records };
}

/**
 * The number of a batch whose header is readable, even when its records are not: a page that
 * cannot read a batch still acknowledges it and asks for keyframes.
 */
export function readFrameBatchNumber(message: ArrayBuffer): number | null {
  if (message.byteLength < FRAME_BATCH_HEADER_BYTES) return null;
  const view = new DataView(message);
  if (view.getUint8(0) !== FRAME_BATCH_VERSION) return null;
  if (view.getUint8(1) !== 0 || view.getUint8(2) !== 0 || view.getUint8(3) !== 0) return null;
  return view.getUint32(4, true);
}

/** One record to write: a subscription and a whole frame message. */
export interface FrameBatchInput {
  subscription: number;
  message: ArrayBuffer;
}

/** The batch message for `records`, numbered `number`. */
export function encodeFrameBatch(number: number, records: readonly FrameBatchInput[]): ArrayBuffer {
  if (records.length > MAX_PUSH_BATCH_RECORDS) {
    throw new BridgeValidationRangeError("a batch carries too many records");
  }
  let bytes = FRAME_BATCH_HEADER_BYTES;
  for (const record of records) {
    if (record.message.byteLength < FRAME_HEADER_BYTES) {
      throw new BridgeValidationRangeError("a batch record is no frame message");
    }
    bytes += 8 + record.message.byteLength;
  }
  if (bytes > PUSH_BATCH_MAX_BYTES) {
    throw new BridgeValidationRangeError("a batch is too long");
  }
  const message = new ArrayBuffer(bytes);
  const view = new DataView(message);
  view.setUint8(0, FRAME_BATCH_VERSION);
  view.setUint8(1, 0);
  view.setUint8(2, 0);
  view.setUint8(3, 0);
  view.setUint32(4, number, true);
  let at = FRAME_BATCH_HEADER_BYTES;
  for (const record of records) {
    view.setUint32(at, record.subscription, true);
    view.setUint32(at + 4, record.message.byteLength, true);
    new Uint8Array(message, at + 8, record.message.byteLength).set(new Uint8Array(record.message));
    at += 8 + record.message.byteLength;
  }
  return message;
}
