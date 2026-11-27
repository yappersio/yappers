// What a sticker's WebP container says about itself, read without decoding a
// pixel: its canvas, whether it is animated, and how long one loop runs. The
// bounds mirror `crates/hub-core/src/sticker.rs`; the host is the authority
// (it decodes every frame before a sticker is stored or shown), this reader
// only lets the UI pause animation and lets the bundled-pack test hold every
// pack to the same rules at build time.

/** The largest width or height a sticker may have. */
export const STICKER_MAX_DIMENSION = 320;
/** The largest canonical sticker file. */
export const STICKER_MAX_BYTES = 512 * 1024;
/** The most frames an animated sticker may have. */
export const STICKER_MAX_FRAMES = 60;
/** The longest one loop of an animated sticker may run. */
export const STICKER_MAX_DURATION_MS = 3_000;
/** The shortest time one frame may show. */
export const STICKER_MIN_FRAME_MS = 20;

export interface StickerWebpInfo {
  width: number;
  height: number;
  /** Frame count; 1 for a still sticker. */
  frames: number;
  /** One loop's length; 0 for a still sticker. */
  durationMs: number;
  /** The shortest frame delay; 0 for a still sticker. */
  minFrameMs: number;
  /** Whether the container carries only the chunks that draw it. */
  canonical: boolean;
}

const DRAWING_CHUNKS = new Set(["VP8X", "ANIM", "ANMF"]);
const FRAME_CHUNKS = new Set(["ALPH", "VP8 ", "VP8L"]);

function fourcc(bytes: Uint8Array, at: number): string {
  return String.fromCharCode(bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]);
}

function u24(bytes: Uint8Array, at: number): number {
  return bytes[at] | (bytes[at + 1] << 8) | (bytes[at + 2] << 16);
}

function u32(bytes: Uint8Array, at: number): number {
  return (bytes[at] | (bytes[at + 1] << 8) | (bytes[at + 2] << 16) | (bytes[at + 3] << 24)) >>> 0;
}

/** The RIFF chunks in `bytes[start, end)`, or `null` when one runs past the end. */
function chunks(bytes: Uint8Array, start: number, end: number): { id: string; at: number; size: number }[] | null {
  const found: { id: string; at: number; size: number }[] = [];
  let at = start;
  while (at < end) {
    if (at + 8 > end) return null;
    const size = u32(bytes, at + 4);
    if (at + 8 + size > end) return null;
    found.push({ id: fourcc(bytes, at), at: at + 8, size });
    at += 8 + size + (size & 1);
  }
  return found;
}

/**
 * What a WebP says about itself, or `null` for anything that is not a
 * well-formed WebP container. A still WebP reports one frame and no
 * duration; its canvas comes from `VP8X`, `VP8L` or `VP8 `.
 */
export function readStickerWebp(bytes: Uint8Array): StickerWebpInfo | null {
  if (bytes.length < 20 || fourcc(bytes, 0) !== "RIFF" || fourcc(bytes, 8) !== "WEBP") return null;
  const end = 8 + u32(bytes, 4);
  if (end > bytes.length) return null;
  const list = chunks(bytes, 12, end);
  if (list === null || list.length === 0) return null;
  const first = list[0];
  const still = (width: number, height: number): StickerWebpInfo => ({
    width,
    height,
    frames: 1,
    durationMs: 0,
    minFrameMs: 0,
    canonical: end === bytes.length && list.length === 1,
  });
  if (first.id === "VP8L") {
    if (first.size < 5 || bytes[first.at] !== 0x2f) return null;
    const bits = u32(bytes, first.at + 1);
    return still((bits & 0x3fff) + 1, ((bits >>> 14) & 0x3fff) + 1);
  }
  if (first.id === "VP8 ") {
    if (first.size < 10) return null;
    return still(
      (bytes[first.at + 6] | (bytes[first.at + 7] << 8)) & 0x3fff,
      (bytes[first.at + 8] | (bytes[first.at + 9] << 8)) & 0x3fff,
    );
  }
  if (first.id !== "VP8X" || first.size !== 10) return null;
  const flags = bytes[first.at];
  const width = u24(bytes, first.at + 4) + 1;
  const height = u24(bytes, first.at + 7) + 1;
  if ((flags & 0x02) === 0) {
    return { ...still(width, height), canonical: false };
  }
  let frames = 0;
  let durationMs = 0;
  let minFrameMs = Number.POSITIVE_INFINITY;
  let canonical = end === bytes.length && (flags & ~0x12) === 0;
  for (const chunk of list) {
    if (!DRAWING_CHUNKS.has(chunk.id)) canonical = false;
    if (chunk.id !== "ANMF") continue;
    if (chunk.size < 16) return null;
    const delay = u24(bytes, chunk.at + 12);
    frames += 1;
    durationMs += delay;
    minFrameMs = Math.min(minFrameMs, delay);
    const parts = chunks(bytes, chunk.at + 16, chunk.at + chunk.size);
    if (parts === null) return null;
    if (parts.some((part) => !FRAME_CHUNKS.has(part.id))) canonical = false;
  }
  if (frames === 0) return null;
  return { width, height, frames, durationMs, minFrameMs, canonical };
}

/** Why a sticker file is out of bounds, or `null` when it is a valid sticker. */
export function stickerWebpProblem(bytes: Uint8Array): string | null {
  if (bytes.length === 0 || bytes.length > STICKER_MAX_BYTES) return `size ${bytes.length} bytes`;
  const info = readStickerWebp(bytes);
  if (info === null) return "not a WebP";
  if (!info.canonical) return "carries metadata or non-drawing chunks";
  if (info.width < 1 || info.height < 1 || info.width > STICKER_MAX_DIMENSION || info.height > STICKER_MAX_DIMENSION) {
    return `canvas ${info.width}x${info.height}`;
  }
  if (info.frames > 1 || info.durationMs > 0) {
    if (info.frames > STICKER_MAX_FRAMES) return `${info.frames} frames`;
    if (info.durationMs > STICKER_MAX_DURATION_MS) return `${info.durationMs} ms loop`;
    if (info.minFrameMs < STICKER_MIN_FRAME_MS) return `${info.minFrameMs} ms frame`;
  }
  return null;
}
