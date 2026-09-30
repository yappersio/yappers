// Opens a picked picture for cropping (test round 1, T9): what its bytes say it is, how large, and
// a decoded working copy. The header is read first, so a picture that is no image, or so large
// that decoding it alone could take the webview down, is refused with a reason before any pixel
// is decoded. Sources may be PNG, JPEG, WebP, GIF or BMP -- whatever the webview decodes; only the
// first frame of an animation is used, since the crop always makes a still.

import type { PhotoSize } from "./cropModel";

export type PhotoSourceKind = "png" | "jpeg" | "webp" | "gif" | "bmp";

/** The largest file the editor opens. */
export const SOURCE_MAX_BYTES = 32 * 1024 * 1024;
/** The most pixels a picture may have; beyond it even a scaled decode is not safe. */
export const SOURCE_MAX_PIXELS = 100_000_000;
/** The least a side may have; a smaller picture makes no useful photo. */
export const SOURCE_MIN_SIDE = 32;
/** A working copy's longest side: enough for a 4x zoom into a 384 px output. */
export const WORKING_MAX_SIDE = 2560;
/** A picture with more pixels than this is decoded scaled down, not in full. */
const DIRECT_DECODE_PIXELS = 24_000_000;
/** How much of the file's start the header parse reads. */
const HEAD_BYTES = 512 * 1024;

export type PhotoReadError =
  | "empty"
  | "file_too_big"
  | "not_an_image"
  | "too_many_pixels"
  | "too_small"
  | "unreadable";

export interface PhotoSource {
  bitmap: ImageBitmap;
  size: PhotoSize;
  kind: PhotoSourceKind;
}

export type PhotoReadResult =
  | { kind: "read"; source: PhotoSource }
  | { kind: "failed"; error: PhotoReadError };

/** `createImageBitmap`, or a stand-in for tests. */
export type PhotoDecoder = (image: ImageBitmapSource, options?: ImageBitmapOptions) => Promise<ImageBitmap>;

const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

function startsWith(bytes: Uint8Array, prefix: readonly number[], at = 0): boolean {
  return prefix.every((byte, index) => bytes[at + index] === byte);
}

function ascii(text: string): number[] {
  return Array.from(text, (character) => character.charCodeAt(0));
}

/** What `head` -- a picture file's first bytes -- says the file is, or `null` when it is none of the five. */
export function sniffPhotoKind(head: Uint8Array): PhotoSourceKind | null {
  if (startsWith(head, PNG_SIGNATURE)) return "png";
  if (startsWith(head, [0xff, 0xd8, 0xff])) return "jpeg";
  if (startsWith(head, ascii("GIF87a")) || startsWith(head, ascii("GIF89a"))) return "gif";
  if (head.length >= 12 && startsWith(head, ascii("RIFF")) && startsWith(head, ascii("WEBP"), 8)) {
    return "webp";
  }
  if (startsWith(head, ascii("BM"))) return "bmp";
  return null;
}

function u16le(bytes: Uint8Array, at: number): number {
  return bytes[at] | (bytes[at + 1] << 8);
}

function u16be(bytes: Uint8Array, at: number): number {
  return (bytes[at] << 8) | bytes[at + 1];
}

function u24le(bytes: Uint8Array, at: number): number {
  return bytes[at] | (bytes[at + 1] << 8) | (bytes[at + 2] << 16);
}

function u32le(bytes: Uint8Array, at: number): number {
  return (bytes[at] | (bytes[at + 1] << 8) | (bytes[at + 2] << 16) | (bytes[at + 3] << 24)) >>> 0;
}

function u32be(bytes: Uint8Array, at: number): number {
  return ((bytes[at] << 24) | (bytes[at + 1] << 16) | (bytes[at + 2] << 8) | bytes[at + 3]) >>> 0;
}

function pngSize(head: Uint8Array): PhotoSize | null {
  // The header chunk comes first: 13 bytes of data, named IHDR.
  if (head.length < 24 || u32be(head, 8) !== 13 || !startsWith(head, ascii("IHDR"), 12)) return null;
  return { width: u32be(head, 16), height: u32be(head, 20) };
}

function gifSize(head: Uint8Array): PhotoSize | null {
  if (head.length < 10) return null;
  return { width: u16le(head, 6), height: u16le(head, 8) };
}

function bmpSize(head: Uint8Array): PhotoSize | null {
  // The bitmap header follows the 14-byte file header: OS/2 (12) or one of the Windows sizes.
  if (head.length < 26 || ![12, 40, 52, 56, 64, 108, 124].includes(u32le(head, 14))) return null;
  // The height is negative in a top-down bitmap.
  const height = u32le(head, 22) | 0;
  return { width: u32le(head, 18) | 0, height: Math.abs(height) };
}

function webpSize(head: Uint8Array): PhotoSize | null {
  if (head.length < 30) return null;
  const chunk = String.fromCharCode(head[12], head[13], head[14], head[15]);
  if (chunk === "VP8 ") {
    // A frame tag, the start code, then 14-bit sizes.
    if (!startsWith(head, [0x9d, 0x01, 0x2a], 23)) return null;
    return { width: u16le(head, 26) & 0x3fff, height: u16le(head, 28) & 0x3fff };
  }
  if (chunk === "VP8L") {
    if (head[20] !== 0x2f) return null;
    const bits = u32le(head, 21);
    return { width: (bits & 0x3fff) + 1, height: ((bits >>> 14) & 0x3fff) + 1 };
  }
  if (chunk === "VP8X") {
    return { width: u24le(head, 24) + 1, height: u24le(head, 27) + 1 };
  }
  return null;
}

function jpegSize(head: Uint8Array): PhotoSize | null {
  let offset = 2;
  while (offset + 4 <= head.length) {
    if (head[offset] !== 0xff) return null;
    while (head[offset] === 0xff) offset += 1;
    const marker = head[offset];
    offset += 1;
    // Markers without a length: a fill byte, restarts, the start and end of the image.
    if (marker === 0x01 || (marker >= 0xd0 && marker <= 0xd9)) continue;
    if (offset + 2 > head.length) return null;
    const length = u16be(head, offset);
    if (length < 2) return null;
    const isFrame =
      (marker >= 0xc0 && marker <= 0xc3) ||
      (marker >= 0xc5 && marker <= 0xc7) ||
      (marker >= 0xc9 && marker <= 0xcb) ||
      (marker >= 0xcd && marker <= 0xcf);
    if (isFrame) {
      if (offset + 7 > head.length) return null;
      return { width: u16be(head, offset + 5), height: u16be(head, offset + 3) };
    }
    offset += length;
  }
  return null;
}

/**
 * The pixel size a picture's header states (not corrected for a JPEG's EXIF rotation), or `null`
 * when the header is truncated or malformed.
 */
export function readPhotoSize(head: Uint8Array, kind: PhotoSourceKind): PhotoSize | null {
  const size =
    kind === "png"
      ? pngSize(head)
      : kind === "gif"
        ? gifSize(head)
        : kind === "bmp"
          ? bmpSize(head)
          : kind === "webp"
            ? webpSize(head)
            : jpegSize(head);
  return size !== null && size.width > 0 && size.height > 0 ? size : null;
}

/** `createImageBitmap` asking for the EXIF rotation to be applied; an engine that does not know the option is asked without it. */
const decodeInWebview: PhotoDecoder = async (image, options) => {
  try {
    return await createImageBitmap(image, { imageOrientation: "from-image", ...options });
  } catch (error) {
    if (!(error instanceof TypeError)) throw error;
    return createImageBitmap(image, options);
  }
};

/** A resize to `side` pixels along the longer of the two sides, the other following the aspect. */
function resizeAlongLongSide(size: PhotoSize, side: number): ImageBitmapOptions {
  return size.width >= size.height
    ? { resizeWidth: side, resizeQuality: "high" }
    : { resizeHeight: side, resizeQuality: "high" };
}

/** The working copy of a picture: decoded whole while it is moderate, scaled down while it is large. */
async function decodeWorking(file: Blob, size: PhotoSize | null, decode: PhotoDecoder): Promise<ImageBitmap> {
  const huge = size !== null && size.width * size.height > DIRECT_DECODE_PIXELS;
  const bitmap = huge ? await decode(file, resizeAlongLongSide(size, WORKING_MAX_SIDE)) : await decode(file);
  const dimensions = { width: bitmap.width, height: bitmap.height };
  if (Math.max(dimensions.width, dimensions.height) <= WORKING_MAX_SIDE) return bitmap;
  try {
    const scaled = await decode(bitmap, resizeAlongLongSide(dimensions, WORKING_MAX_SIDE));
    bitmap.close();
    return scaled;
  } catch {
    // An engine that cannot scale keeps the full copy: it is large but usable.
    return bitmap;
  }
}

/**
 * Reads `file` for the crop: refuses an empty file, one over `SOURCE_MAX_BYTES`, one that is no
 * picture of the five kinds, and one whose header states too many pixels, before decoding
 * anything; then decodes a working copy no larger than `WORKING_MAX_SIDE`. A corrupt picture the
 * webview cannot decode is `unreadable`.
 */
export async function readPhoto(file: Blob, decode: PhotoDecoder = decodeInWebview): Promise<PhotoReadResult> {
  if (file.size === 0) return { kind: "failed", error: "empty" };
  if (file.size > SOURCE_MAX_BYTES) return { kind: "failed", error: "file_too_big" };
  let head: Uint8Array;
  try {
    head = new Uint8Array(await file.slice(0, HEAD_BYTES).arrayBuffer());
  } catch {
    return { kind: "failed", error: "unreadable" };
  }
  const kind = sniffPhotoKind(head);
  if (kind === null) return { kind: "failed", error: "not_an_image" };
  const stated = readPhotoSize(head, kind);
  if (stated !== null && stated.width * stated.height > SOURCE_MAX_PIXELS) {
    return { kind: "failed", error: "too_many_pixels" };
  }
  let bitmap: ImageBitmap;
  try {
    bitmap = await decodeWorking(file, stated, decode);
  } catch {
    return { kind: "failed", error: "unreadable" };
  }
  const size = { width: bitmap.width, height: bitmap.height };
  if (size.width < 1 || size.height < 1) {
    bitmap.close();
    return { kind: "failed", error: "unreadable" };
  }
  if (Math.min(size.width, size.height) < SOURCE_MIN_SIDE) {
    bitmap.close();
    return { kind: "failed", error: "too_small" };
  }
  return { kind: "read", source: { bitmap, size, kind } };
}
