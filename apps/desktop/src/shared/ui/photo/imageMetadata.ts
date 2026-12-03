// The parts of an encoded photo a Space image may carry (2026-12-04, owner bug: a Space icon
// picked in the create form or in the Space settings never saved). The backend
// (`hub_net::validate_room_avatar` / `validate_room_cover`) takes only an allow-list of PNG chunks
// and JPEG segments, so no metadata leaves the device inside an image. The webview's canvas
// encoder (Chromium / WebView2, Edge 158 checked) writes an ICC_PROFILE APP2 segment into every
// JPEG it encodes, which that list refuses, so every photo-like icon or cover was refused at
// save. The crop writes only what it drew, so this drops everything outside the same allow-list
// before the bytes are sized and sent. Bytes this cannot parse are returned unchanged, and the
// backend refuses them with its own reason.

import type { PhotoMediaType } from "./photoEncoding";

const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

/** The PNG chunks a room image may hold (`PNG_ALLOWED_CHUNKS` in `hub-net/src/room_branding.rs`). */
export const PNG_ALLOWED_CHUNKS: readonly string[] = [
  "IHDR", "PLTE", "IDAT", "IEND", "tRNS", "gAMA", "cHRM", "sRGB", "pHYs",
];

function startsWith(bytes: Uint8Array, prefix: readonly number[], at = 0): boolean {
  if (bytes.length < at + prefix.length) return false;
  return prefix.every((byte, index) => bytes[at + index] === byte);
}

function ascii(bytes: Uint8Array, start: number, length: number): string {
  return String.fromCharCode(...bytes.subarray(start, start + length));
}

/**
 * Whether a JPEG segment before the scan may stand in a room image (`jpeg_segment_allowed` in
 * `hub-net/src/room_branding.rs`): the frame, its tables, a JFIF APP0 and an Adobe APP14.
 */
export function jpegSegmentAllowed(marker: number, payload: Uint8Array): boolean {
  if (marker === 0xc4 || marker === 0xda || marker === 0xdb || marker === 0xdd) return true;
  if (marker >= 0xc0 && marker <= 0xcf) return marker !== 0xc8 && marker !== 0xcc;
  if (marker === 0xe0) return ascii(payload, 0, 5) === "JFIF\0";
  if (marker === 0xee) return ascii(payload, 0, 5) === "Adobe";
  return false;
}

function stripJpeg(bytes: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer> {
  if (!startsWith(bytes, [0xff, 0xd8])) return bytes;
  const kept: Uint8Array[] = [bytes.subarray(0, 2)];
  let at = 2;
  while (at + 4 <= bytes.length) {
    if (bytes[at] !== 0xff) return bytes;
    const marker = bytes[at + 1]!;
    // Fill bytes before a marker.
    if (marker === 0xff) {
      at += 1;
      continue;
    }
    const length = (bytes[at + 2]! << 8) | bytes[at + 3]!;
    if (length < 2 || at + 2 + length > bytes.length) return bytes;
    const segment = bytes.subarray(at, at + 2 + length);
    if (marker === 0xda) {
      // The scan and everything after it (the entropy-coded data and EOI) stay as they are.
      kept.push(bytes.subarray(at));
      return concat(kept);
    }
    if (jpegSegmentAllowed(marker, segment.subarray(4))) kept.push(segment);
    else if (!(marker >= 0xe0 && marker <= 0xef) && marker !== 0xfe) return bytes;
    at += 2 + length;
  }
  return bytes;
}

function stripPng(bytes: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer> {
  if (!startsWith(bytes, PNG_SIGNATURE)) return bytes;
  const kept: Uint8Array[] = [bytes.subarray(0, 8)];
  let at = 8;
  while (at + 12 <= bytes.length) {
    const length = ((bytes[at]! << 24) | (bytes[at + 1]! << 16) | (bytes[at + 2]! << 8) | bytes[at + 3]!) >>> 0;
    const end = at + 12 + length;
    if (end > bytes.length) return bytes;
    const type = ascii(bytes, at + 4, 4);
    // An ancillary chunk (lower-case first letter) outside the list goes; a critical one never
    // does, since the image needs it -- the backend refuses an unknown one itself.
    const ancillary = (bytes[at + 4]! & 0x20) !== 0;
    if (PNG_ALLOWED_CHUNKS.includes(type) || !ancillary) kept.push(bytes.subarray(at, end));
    at = end;
    if (type === "IEND") return at === bytes.length ? concat(kept) : bytes;
  }
  return bytes;
}

function concat(parts: readonly Uint8Array[]): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(parts.reduce((total, part) => total + part.length, 0));
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

/** `bytes` with every PNG chunk or JPEG segment outside the room-image allow-list removed. */
export function stripImageMetadata(bytes: Uint8Array<ArrayBuffer>, type: PhotoMediaType): Uint8Array<ArrayBuffer> {
  if (type === "image/jpeg") return stripJpeg(bytes);
  if (type === "image/png") return stripPng(bytes);
  return bytes;
}
