// Tiny generated SVG Space avatars: a full-bleed square two-stop gradient
// with a glyph, handed to the app as the base64 image
// `scoped_space_avatar_image` answers. The tile that shows it does the
// rounding, so square and round tiles alike get no slivers or baked marks.

const AVATAR_PIXELS = 128;

export function avatarSvg({ from, to, glyph }) {
  return [
    `<svg xmlns="http://www.w3.org/2000/svg" width="${AVATAR_PIXELS}" height="${AVATAR_PIXELS}" viewBox="0 0 128 128">`,
    "<defs><linearGradient id=\"g\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">",
    `<stop offset="0" stop-color="${from}"/><stop offset="1" stop-color="${to}"/>`,
    "</linearGradient></defs>",
    "<rect width=\"128\" height=\"128\" fill=\"url(#g)\"/>",
    "<text x=\"64\" y=\"78\" text-anchor=\"middle\" font-family=\"Segoe UI, Arial, sans-serif\"",
    ` font-size="44" font-weight="700" fill="#ffffff">${glyph}</text>`,
    "</svg>",
  ].join("");
}

/** The avatar image as `scoped_space_avatar_image` answers it. */
export function avatarImage(spec) {
  return {
    mediaType: "image/svg+xml",
    pixelWidth: AVATAR_PIXELS,
    pixelHeight: AVATAR_PIXELS,
    dataBase64: btoa(avatarSvg(spec)),
  };
}

/** The media type an uploaded avatar's leading base64 bytes name. */
export function sniffAvatarMediaType(base64) {
  if (base64.startsWith("iVBOR")) return "image/png";
  if (base64.startsWith("/9j/")) return "image/jpeg";
  if (base64.startsWith("R0lGOD")) return "image/gif";
  if (base64.startsWith("UklGR")) return "image/webp";
  if (base64.startsWith("PHN2Zy") || base64.startsWith("PD94")) return "image/svg+xml";
  return "image/png";
}

// ---------------------------------------------------------------------------
// Profile photos (test round 1, T9): small still PNGs a friend's or a Space
// member's profile card would carry, made here without a canvas or zlib (stored
// deflate blocks), so the Node harnesses and the page mock make the same bytes.
// A portrait on a gradient: enough for the crop, the shape masks and the
// fallbacks of every look to show what a real photo does.

const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
const PHOTO_PIXELS = 96;

const CRC_TABLE = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});

function crc32(bytes) {
  let crc = 0xffffffff;
  for (const byte of bytes) crc = CRC_TABLE[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}

function adler32(bytes) {
  let a = 1;
  let b = 0;
  for (const byte of bytes) {
    a = (a + byte) % 65521;
    b = (b + a) % 65521;
  }
  return ((b << 16) | a) >>> 0;
}

function be32(value) {
  return [(value >>> 24) & 255, (value >>> 16) & 255, (value >>> 8) & 255, value & 255];
}

function pngChunk(type, data) {
  const body = [...Array.from(type, (character) => character.charCodeAt(0)), ...data];
  return [...be32(data.length), ...body, ...be32(crc32(body))];
}

/** A zlib stream of `raw` in stored (uncompressed) blocks. */
function zlibStored(raw) {
  const out = [0x78, 0x01];
  for (let offset = 0; offset < raw.length || offset === 0; offset += 0xffff) {
    const block = raw.slice(offset, offset + 0xffff);
    const last = offset + 0xffff >= raw.length;
    out.push(last ? 1 : 0, block.length & 255, block.length >>> 8, ~block.length & 255, (~block.length >>> 8) & 255);
    for (const byte of block) out.push(byte);
  }
  out.push(...be32(adler32(raw)));
  return out;
}

const clamp01 = (value) => Math.min(1, Math.max(0, value));
const mix = (a, b, t) => Math.round(a + (b - a) * t);

/** The share of a pixel `distance` (in pixels) inside a shape's edge: an anti-aliased edge. */
const coverage = (distance) => clamp01(distance + 0.5);

/**
 * A `PHOTO_PIXELS` square RGB PNG: a diagonal gradient from `from` to `to`, a head in `skin`
 * and shoulders in `cloth` (each `[r, g, b]`). Deterministic, about 27 KB.
 */
export function photoPng({ from, to, skin, cloth }) {
  const size = PHOTO_PIXELS;
  const raw = [];
  for (let y = 0; y < size; y += 1) {
    raw.push(0);
    for (let x = 0; x < size; x += 1) {
      const t = clamp01((y / size) * 0.8 + (x / size) * 0.2);
      let pixel = [mix(from[0], to[0], t), mix(from[1], to[1], t), mix(from[2], to[2], t)];
      // Shoulders: an ellipse rising from below the frame.
      const shoulders = Math.hypot((x - size * 0.5) / (size * 0.38), (y - size * 1.04) / (size * 0.34));
      const shoulderShare = coverage((1 - shoulders) * size * 0.34);
      pixel = pixel.map((channel, i) => mix(channel, cloth[i], shoulderShare));
      // Head: a circle above them.
      const head = Math.hypot(x - size * 0.5, y - size * 0.4) - size * 0.17;
      const headShare = coverage(-head);
      pixel = pixel.map((channel, i) => mix(channel, skin[i], headShare));
      raw.push(...pixel);
    }
  }
  const header = [...be32(size), ...be32(size), 8, 2, 0, 0, 0];
  return new Uint8Array([
    ...PNG_SIGNATURE,
    ...pngChunk("IHDR", header),
    ...pngChunk("IDAT", zlibStored(raw)),
    ...pngChunk("IEND", []),
  ]);
}

/** Bytes as standard base64. */
export function bytesToBase64(bytes) {
  let binary = "";
  for (let offset = 0; offset < bytes.length; offset += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(offset, offset + 0x8000));
  }
  return btoa(binary);
}

/** The people the default fixtures give a profile photo, by person key. */
export const PHOTO_SPECS = {
  aiko: { from: [255, 154, 139], to: [255, 106, 136], skin: [246, 208, 178], cloth: [58, 66, 92] },
  kenji: { from: [67, 198, 172], to: [25, 84, 123], skin: [232, 190, 152], cloth: [235, 235, 228] },
  sofia: { from: [161, 140, 209], to: [251, 194, 235], skin: [240, 200, 170], cloth: [40, 40, 52] },
  mert: { from: [250, 208, 100], to: [232, 96, 60], skin: [214, 166, 130], cloth: [46, 90, 128] },
  ada: { from: [132, 250, 176], to: [70, 140, 200], skin: [225, 178, 146], cloth: [120, 40, 70] },
  lina: { from: [255, 236, 210], to: [252, 182, 159], skin: [198, 146, 112], cloth: [30, 60, 60] },
};
