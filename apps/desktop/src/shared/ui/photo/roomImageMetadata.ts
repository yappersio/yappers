// Drops what a Space icon, group photo or cover may not carry before it leaves the device. The
// backend (`hub_net::validate_room_avatar` / `validate_room_cover`) takes only an allow-list of PNG
// chunks and JPEG segments and refuses any other, so no metadata travels inside a Space image. A
// canvas export does not always stay inside that list: WebKit (macOS/iOS WKWebView) encodes through
// ImageIO, which can write an ICC profile (PNG iCCP, JPEG APP2), text chunks or an Exif APP1. This
// filter keeps exactly what the backend allows and leaves the picture itself byte for byte, so an
// honest upload from an Apple device is not refused. Bytes it cannot walk are returned unchanged:
// the backend then refuses them as it would have anyway.

const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a] as const;

/** The PNG chunks the backend allows (`PNG_ALLOWED_CHUNKS` in `room_branding.rs`). */
const PNG_ALLOWED_CHUNKS: ReadonlySet<string> = new Set([
  "IHDR", "PLTE", "IDAT", "IEND", "tRNS", "gAMA", "cHRM", "sRGB", "pHYs",
]);

/** `bytes` with every chunk outside the allow-list dropped; a kept chunk keeps its own CRC. */
function stripPng<B extends ArrayBufferLike>(bytes: Uint8Array<B>): Uint8Array<B> | Uint8Array<ArrayBuffer> {
  if (bytes.length < PNG_SIGNATURE.length || PNG_SIGNATURE.some((value, index) => bytes[index] !== value)) {
    return bytes;
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const kept: Array<[number, number]> = [[0, PNG_SIGNATURE.length]];
  let offset: number = PNG_SIGNATURE.length;
  let dropped = false;
  while (offset < bytes.length) {
    if (offset + 8 > bytes.length) return bytes;
    const length = view.getUint32(offset);
    const end = offset + 12 + length;
    if (end > bytes.length) return bytes;
    const type = String.fromCharCode(bytes[offset + 4], bytes[offset + 5], bytes[offset + 6], bytes[offset + 7]);
    if (PNG_ALLOWED_CHUNKS.has(type)) kept.push([offset, end]);
    else dropped = true;
    offset = end;
    if (type === "IEND") break;
  }
  return dropped ? join(bytes, kept, offset) : bytes;
}

/**
 * Whether a JPEG segment before the scan may stay, as `jpeg_segment_allowed` in `room_branding.rs`
 * decides: the frame (SOFn), its tables (DHT, DQT, DRI), a JFIF APP0 and an Adobe APP14.
 */
function jpegSegmentAllowed(marker: number, payload: Uint8Array): boolean {
  if (marker === 0xc4 || marker === 0xdb || marker === 0xdd) return true;
  if (marker >= 0xc0 && marker <= 0xcf) return marker !== 0xc8 && marker !== 0xcc;
  if (marker === 0xe0) return startsWith(payload, "JFIF\0");
  if (marker === 0xee) return startsWith(payload, "Adobe");
  return false;
}

/** `bytes` with every segment before the first scan that the backend refuses dropped. */
function stripJpeg<B extends ArrayBufferLike>(bytes: Uint8Array<B>): Uint8Array<B> | Uint8Array<ArrayBuffer> {
  if (bytes.length < 4 || bytes[0] !== 0xff || bytes[1] !== 0xd8) return bytes;
  const kept: Array<[number, number]> = [[0, 2]];
  let offset = 2;
  let dropped = false;
  for (;;) {
    if (offset + 4 > bytes.length || bytes[offset] !== 0xff) return bytes;
    const marker = bytes[offset + 1];
    // The scan header and everything after it -- the coded picture and its end -- stay as they are.
    if (marker === 0xda) {
      kept.push([offset, bytes.length]);
      return dropped ? join(bytes, kept, bytes.length) : bytes;
    }
    if (marker === 0xd8 || marker === 0xd9 || marker === 0x00 || marker === 0x01 || marker === 0xff
      || (marker >= 0xd0 && marker <= 0xd7)) {
      return bytes;
    }
    const length = (bytes[offset + 2] << 8) | bytes[offset + 3];
    const end = offset + 2 + length;
    if (length < 2 || end > bytes.length) return bytes;
    if (jpegSegmentAllowed(marker, bytes.subarray(offset + 4, end))) kept.push([offset, end]);
    else dropped = true;
    offset = end;
  }
}

function startsWith(bytes: Uint8Array, prefix: string): boolean {
  if (bytes.length < prefix.length) return false;
  for (let index = 0; index < prefix.length; index += 1) {
    if (bytes[index] !== prefix.charCodeAt(index)) return false;
  }
  return true;
}

/** The kept ranges of `bytes` in order, then whatever trails `tail` (left for the backend to judge). */
function join(bytes: Uint8Array, kept: Array<[number, number]>, tail: number): Uint8Array<ArrayBuffer> {
  const ranges = tail < bytes.length ? [...kept, [tail, bytes.length] as [number, number]] : kept;
  const out = new Uint8Array(ranges.reduce((total, [start, end]) => total + end - start, 0));
  let at = 0;
  for (const [start, end] of ranges) {
    out.set(bytes.subarray(start, end), at);
    at += end - start;
  }
  return out;
}

/**
 * A canvas-encoded Space image (`image/png` or `image/jpeg`) with only the chunks or segments the
 * backend takes; any other type is returned as it is.
 */
export function stripRoomImageMetadata<B extends ArrayBufferLike>(
  bytes: Uint8Array<B>,
  mediaType: string,
): Uint8Array<B> | Uint8Array<ArrayBuffer> {
  if (mediaType === "image/png") return stripPng(bytes);
  if (mediaType === "image/jpeg") return stripJpeg(bytes);
  return bytes;
}
