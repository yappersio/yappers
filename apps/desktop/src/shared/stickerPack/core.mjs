// Sticker pack maker core: one dependency-free module the website tool and the app share.
//
// It builds exactly the pack Yappers imports from a link (docs/design/sticker-packs.md):
// a folder with pack.json and its images. The rules mirror the app's own reader,
// apps/desktop/src-tauri/src/sticker_pack_link.rs (parse_manifest, resolve_file_url, the
// PACK_* limits) and the image pipeline it hands every file to (hub_app::import_sticker:
// PNG, JPEG, WebP and GIF; animated GIF and WebP are converted on import, animated PNG is
// refused). Nothing here touches the DOM except rasterizeStill, which takes a document.

/** @typedef {"png" | "apng" | "jpeg" | "gif" | "webp" | "svg"} ImageKind */
/** @typedef {{ kind: ImageKind | null, animated: boolean, width: number | null, height: number | null }} Sniffed */
/** @typedef {{ file: string, bytes: Uint8Array, title: string, emoji: string[], animated: boolean }} PackSticker */
/** @typedef {{ title: string, author: string, license: string, cover: string, stickers: PackSticker[] }} PackInput */
/** @typedef {{ where: "pack" | number, field: string, code: string }} PackProblem */

/** The limits the app enforces when it imports a linked pack. */
export const LIMITS = Object.freeze({
  /** pack.json at most this many bytes (PACK_MANIFEST_MAX_BYTES). */
  manifestBytes: 64 * 1024,
  /** Every image at most this many bytes before conversion (PACK_IMAGE_MAX_BYTES). */
  imageBytes: 2 * 1024 * 1024,
  /** At most this many stickers (PACK_MAX_STICKERS). */
  stickers: 120,
  /** Text fields at most this many UTF-8 bytes (PACK_TEXT_BYTES). */
  textBytes: 64,
  /** At most 8 emoji per sticker, each at most 32 bytes. */
  emoji: 8,
  emojiBytes: 32,
  /** The whole pack after conversion; the app stops importing past this. */
  packBytes: 30 * 1024 * 1024,
  /** A sticker's canvas (STICKER_MAX_DIMENSION). */
  dimension: 320,
  /** The longest side of a source picture; a header that claims more is refused before decode. */
  maxSide: 8192,
  /** The most decoded pixels (RGBA) a picture may have; a larger header is refused before decode. */
  rasterBytes: 64 * 1024 * 1024,
  /** The pack id the format asks for: lowercase letters, digits and -, at most 48 characters. */
  idChars: 48,
});

/** The licenses the format suggests (and the in-app catalog accepts). */
export const LICENSES = Object.freeze(["CC0-1.0", "CC-BY-4.0", "MIT", "Apache-2.0"]);

const encoder = new TextEncoder();
/** @param {string} text */
export const utf8Length = (text) => encoder.encode(text).length;

/**
 * The app's text rule: trimmed, not empty, at most 64 bytes, no control characters.
 * @param {string} value
 * @returns {string | null} the trimmed text, or null when the app would refuse it
 */
export function cleanText(value) {
  const text = String(value ?? "").trim();
  if (!text || utf8Length(text) > LIMITS.textBytes || /\p{Cc}/u.test(text)) return null;
  return text;
}

/**
 * Splits an emoji field ("👋 🙂" or "👋,🙂") into at most 8 entries the app keeps.
 * @param {string} value
 */
export function parseEmoji(value) {
  return String(value ?? "")
    .split(/[\s,]+/u)
    .filter((entry) => entry && utf8Length(entry) <= LIMITS.emojiBytes)
    .slice(0, LIMITS.emoji);
}

/** Letters that do not decompose into a base letter plus accents. */
const SLUG_LETTERS = { ı: "i", İ: "i", ß: "ss", ø: "o", Ø: "o", æ: "ae", Æ: "ae", œ: "oe", Œ: "oe", ł: "l", Ł: "l", đ: "d", Đ: "d" };

/**
 * A lowercase slug of letters, digits and -, for the pack id and file names.
 * @param {string} text
 * @param {string} fallback
 * @param {number} [max]
 */
export function slugify(text, fallback, max = LIMITS.idChars) {
  const slug = String(text ?? "")
    .replace(/[ıİßøØæÆœŒłŁđĐ]/g, (char) => SLUG_LETTERS[char])
    .normalize("NFKD")
    .replace(/[̀-ͯ]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, max)
    .replace(/-+$/g, "");
  return slug || fallback;
}

/**
 * A file name the app's path rule accepts: letters, digits, -, _ and ., unique in the pack.
 * @param {string} title
 * @param {number} index
 * @param {string} extension
 * @param {Set<string>} taken
 */
export function fileName(title, index, extension, taken) {
  const base = slugify(title, `sticker-${index + 1}`, 40);
  let name = `${base}.${extension}`;
  for (let n = 2; taken.has(name); n += 1) name = `${base}-${n}.${extension}`;
  taken.add(name);
  return name;
}

/** The app's file path rule (resolve_file_url and safe_segment). @param {string} file */
export function safeFilePath(file) {
  return (
    typeof file === "string" &&
    file.length > 0 &&
    file.length <= 255 &&
    !file.startsWith("/") &&
    !file.includes("\\") &&
    !file.includes(":") &&
    file.split("/").every((segment) => segment.length > 0 && segment.length <= 255 && segment !== "." && segment !== ".." && /^[A-Za-z0-9._-]+$/.test(segment))
  );
}

const ascii = (bytes, start, text) => [...text].every((char, i) => bytes[start + i] === char.charCodeAt(0));
const u16be = (bytes, at) => (bytes[at] << 8) | bytes[at + 1];
const u16le = (bytes, at) => bytes[at] | (bytes[at + 1] << 8);
const u24le = (bytes, at) => bytes[at] | (bytes[at + 1] << 8) | (bytes[at + 2] << 16);
const u32be = (bytes, at) => ((bytes[at] << 24) | (bytes[at + 1] << 16) | (bytes[at + 2] << 8) | bytes[at + 3]) >>> 0;
const u32le = (bytes, at) => (bytes[at] | (bytes[at + 1] << 8) | (bytes[at + 2] << 16) | (bytes[at + 3] << 24)) >>> 0;

/**
 * The frame size a JPEG header declares (any start of frame: C0-CF but DHT C4, JPG C8 and DAC CC),
 * or null when it carries none before its scan.
 * @param {Uint8Array} bytes
 */
function jpegSize(bytes) {
  for (let at = 2; at + 1 < bytes.length; ) {
    if (bytes[at] !== 0xff) {
      at += 1;
      continue;
    }
    let markerAt = at + 1;
    while (markerAt < bytes.length && bytes[markerAt] === 0xff) markerAt += 1;
    if (markerAt >= bytes.length) break;
    const marker = bytes[markerAt];
    at = markerAt + 1;
    // TEM and RST0-7/EOI/SOI carry no length; SOS begins the entropy-coded data.
    if (marker === 0x01 || (marker >= 0xd0 && marker <= 0xd9)) continue;
    if (marker === 0xda || at + 2 > bytes.length) break;
    const length = u16be(bytes, at);
    if (length < 2) break;
    // Every start of frame (C0-CF but DHT C4, JPG C8 and DAC CC) declares the frame's size.
    const startOfFrame = marker >= 0xc0 && marker <= 0xcf && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc;
    if (startOfFrame && at + 7 <= bytes.length) {
      return { width: u16be(bytes, at + 5), height: u16be(bytes, at + 3) };
    }
    at += length;
  }
  return null;
}

/**
 * What an image file is, from its bytes, whether it is animated, and the size its header declares.
 * @param {Uint8Array} bytes
 * @returns {Sniffed}
 */
export function sniff(bytes) {
  if (bytes.length >= 8 && bytes[0] === 0x89 && ascii(bytes, 1, "PNG")) {
    const size = bytes.length >= 24 && ascii(bytes, 12, "IHDR")
      ? { width: u32be(bytes, 16), height: u32be(bytes, 20) }
      : { width: null, height: null };
    // An animated PNG carries an acTL chunk before its first IDAT.
    for (let at = 8; at + 8 <= bytes.length; ) {
      const length = u32be(bytes, at);
      if (ascii(bytes, at + 4, "acTL")) return { kind: "apng", animated: true, ...size };
      if (ascii(bytes, at + 4, "IDAT") || ascii(bytes, at + 4, "IEND")) break;
      at += 12 + length;
    }
    return { kind: "png", animated: false, ...size };
  }
  if (bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) {
    return { kind: "jpeg", animated: false, ...(jpegSize(bytes) ?? { width: null, height: null }) };
  }
  if (bytes.length >= 6 && (ascii(bytes, 0, "GIF87a") || ascii(bytes, 0, "GIF89a"))) {
    // More than one image descriptor means an animation.
    let frames = 0;
    for (let i = 0; i + 1 < bytes.length && frames < 2; i += 1) if (bytes[i] === 0x00 && bytes[i + 1] === 0x2c) frames += 1;
    return {
      kind: "gif",
      animated: frames > 1,
      width: bytes.length >= 10 ? u16le(bytes, 6) : null,
      height: bytes.length >= 10 ? u16le(bytes, 8) : null,
    };
  }
  if (bytes.length >= 12 && ascii(bytes, 0, "RIFF") && ascii(bytes, 8, "WEBP")) {
    // VP8X flags: bit 1 marks an animation.
    const animated = bytes.length >= 21 && ascii(bytes, 12, "VP8X") && (bytes[20] & 0x02) !== 0;
    let size = { width: null, height: null };
    if (bytes.length >= 30 && ascii(bytes, 12, "VP8X")) {
      size = { width: u24le(bytes, 24) + 1, height: u24le(bytes, 27) + 1 };
    } else if (bytes.length >= 25 && ascii(bytes, 12, "VP8L") && bytes[20] === 0x2f) {
      const bits = u32le(bytes, 21);
      size = { width: (bits & 0x3fff) + 1, height: ((bits >>> 14) & 0x3fff) + 1 };
    } else if (bytes.length >= 30 && ascii(bytes, 12, "VP8 ") && bytes[23] === 0x9d && bytes[24] === 0x01 && bytes[25] === 0x2a) {
      size = { width: u16le(bytes, 26) & 0x3fff, height: u16le(bytes, 28) & 0x3fff };
    }
    return { kind: "webp", animated, ...size };
  }
  const head = new TextDecoder().decode(bytes.subarray(0, 512)).trimStart().toLowerCase();
  if (head.startsWith("<svg") || (head.startsWith("<?xml") && head.includes("<svg"))) {
    return { kind: "svg", animated: false, width: null, height: null };
  }
  return { kind: null, animated: false, width: null, height: null };
}

/**
 * How a picked file enters the pack: animated GIF and WebP are kept as they are (the app fits
 * them to 320 px, 3 s and 60 frames on import), every still picture is redrawn into a 320 px
 * PNG, and anything else is refused with a reason code.
 * @param {Uint8Array} bytes
 * @returns {{ action: "keep", extension: "gif" | "webp" } | { action: "rasterize" } | { action: "refuse", code: "type" | "apng" | "too_large" }}
 */
export function plan(bytes) {
  const { kind, animated, width, height } = sniff(bytes);
  if (kind === null) return { action: "refuse", code: "type" };
  if (kind === "apng") return { action: "refuse", code: "apng" };
  // A tiny file can declare an enormous canvas; refuse it before the browser decodes it.
  if (width !== null && height !== null
    && (width > LIMITS.maxSide || height > LIMITS.maxSide || width * height * 4 > LIMITS.rasterBytes)) {
    return { action: "refuse", code: "too_large" };
  }
  if (bytes.length > LIMITS.imageBytes) return { action: "refuse", code: "too_large" };
  if (animated && (kind === "gif" || kind === "webp")) return { action: "keep", extension: kind };
  return { action: "rasterize" };
}

/**
 * Where a w x h picture goes on the square sticker canvas: fitted inside, centred, never enlarged
 * past the canvas.
 * @param {number} width
 * @param {number} height
 * @param {number} [size]
 */
export function fitRect(width, height, size = LIMITS.dimension) {
  const scale = Math.min(size / width, size / height);
  const w = Math.max(1, Math.round(width * scale));
  const h = Math.max(1, Math.round(height * scale));
  return { x: Math.floor((size - w) / 2), y: Math.floor((size - h) / 2), w, h, size };
}

/**
 * Draws a still picture into a transparent 320 x 320 canvas and returns PNG bytes.
 * @param {CanvasImageSource & { width: number, height: number }} image
 * @param {Document} doc
 * @returns {Promise<Uint8Array>}
 */
export async function rasterizeStill(image, doc) {
  const width = "naturalWidth" in image && image.naturalWidth ? image.naturalWidth : image.width;
  const height = "naturalHeight" in image && image.naturalHeight ? image.naturalHeight : image.height;
  if (!width || !height) throw new Error("empty image");
  const rect = fitRect(width, height);
  const canvas = doc.createElement("canvas");
  canvas.width = rect.size;
  canvas.height = rect.size;
  const context = canvas.getContext("2d");
  if (!context) throw new Error("no canvas");
  context.imageSmoothingQuality = "high";
  context.drawImage(image, rect.x, rect.y, rect.w, rect.h);
  const blob = await new Promise((resolve, reject) => canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("encode"))), "image/png"));
  return new Uint8Array(await blob.arrayBuffer());
}

/**
 * Checks a pack and builds its pack.json. Problems name the pack field or the sticker index.
 * @param {PackInput} input
 * @returns {{ problems: PackProblem[], manifest: object | null, id: string }}
 */
export function buildManifest(input) {
  /** @type {PackProblem[]} */
  const problems = [];
  const title = cleanText(input.title);
  const author = cleanText(input.author);
  const license = cleanText(input.license);
  if (!title) problems.push({ where: "pack", field: "title", code: input.title?.trim() ? "text" : "required" });
  if (!author) problems.push({ where: "pack", field: "author", code: input.author?.trim() ? "text" : "required" });
  if (!license) problems.push({ where: "pack", field: "license", code: "required" });
  const stickers = input.stickers ?? [];
  if (stickers.length === 0) problems.push({ where: "pack", field: "stickers", code: "empty" });
  if (stickers.length > LIMITS.stickers) problems.push({ where: "pack", field: "stickers", code: "too_many" });
  let total = 0;
  const files = new Set();
  stickers.forEach((sticker, index) => {
    total += sticker.bytes.length;
    if (!safeFilePath(sticker.file) || files.has(sticker.file)) problems.push({ where: index, field: "file", code: "file" });
    files.add(sticker.file);
    if (sticker.bytes.length > LIMITS.imageBytes) problems.push({ where: index, field: "file", code: "too_large" });
    if (sticker.title && !cleanText(sticker.title)) problems.push({ where: index, field: "title", code: "text" });
  });
  if (total > LIMITS.packBytes) problems.push({ where: "pack", field: "stickers", code: "pack_too_large" });
  const cover = files.has(input.cover) ? input.cover : stickers[0]?.file;
  const id = slugify(input.title, "stickers");
  const manifest = {
    version: 1,
    id,
    title: title ?? "",
    author: author ?? "",
    license: license ?? "",
    ...(cover ? { cover } : {}),
    stickers: stickers.map((sticker) => {
      const entry = { file: sticker.file };
      const stickerTitle = cleanText(sticker.title);
      if (stickerTitle) entry.title = stickerTitle;
      const emoji = (sticker.emoji ?? []).filter((e) => e && utf8Length(e) <= LIMITS.emojiBytes).slice(0, LIMITS.emoji);
      if (emoji.length) entry.emoji = emoji;
      return entry;
    }),
  };
  if (utf8Length(JSON.stringify(manifest, null, 2)) > LIMITS.manifestBytes) problems.push({ where: "pack", field: "stickers", code: "manifest_too_large" });
  return { problems, manifest: problems.length ? null : manifest, id };
}

/**
 * The app's reader, line for line (parse_manifest in sticker_pack_link.rs), so the tool never
 * exports a pack.json the app refuses. Returns null when accepted, or the app's error code.
 * @param {Uint8Array | string} bytes
 * @returns {null | "sticker_pack_too_large" | "sticker_pack_not_a_pack" | "sticker_pack_newer_version" | "sticker_pack_unsafe"}
 */
export function appReadsManifest(bytes) {
  const raw = typeof bytes === "string" ? encoder.encode(bytes) : bytes;
  if (raw.length > LIMITS.manifestBytes) return "sticker_pack_too_large";
  let body;
  try {
    body = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(raw));
  } catch {
    return "sticker_pack_not_a_pack";
  }
  if (!body || typeof body !== "object" || Array.isArray(body)) return "sticker_pack_not_a_pack";
  if ("version" in body) {
    const version = body.version;
    if (!Number.isInteger(version) || version < 0) return "sticker_pack_not_a_pack";
    if (version > 1) return "sticker_pack_newer_version";
    if (version !== 1) return "sticker_pack_not_a_pack";
  }
  const text = (value) => typeof value === "string" && cleanText(value) !== null;
  if (!text(body.id) || !text(body.author) || !text(body.license)) return "sticker_pack_not_a_pack";
  if (!Array.isArray(body.stickers) || body.stickers.length === 0) return "sticker_pack_not_a_pack";
  if (body.stickers.length > LIMITS.stickers) return "sticker_pack_too_large";
  const seen = new Set();
  for (const sticker of body.stickers) {
    if (!sticker || typeof sticker !== "object" || Array.isArray(sticker) || typeof sticker.file !== "string") return "sticker_pack_not_a_pack";
    if (seen.has(sticker.file)) return "sticker_pack_not_a_pack";
    seen.add(sticker.file);
    // Every image is then fetched through resolve_file_url.
    if (!safeFilePath(sticker.file)) return "sticker_pack_unsafe";
  }
  return null;
}

// ---------------------------------------------------------------- zip (stored, no compression)

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

/** @param {Uint8Array} bytes */
export function crc32(bytes) {
  let crc = 0xffffffff;
  for (let i = 0; i < bytes.length; i += 1) crc = CRC_TABLE[(crc ^ bytes[i]) & 0xff] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}

/**
 * A zip archive with every entry stored as is (images are already compressed).
 * @param {{ name: string, bytes: Uint8Array }[]} entries
 * @param {Date} [date]
 * @returns {Uint8Array}
 */
export function zip(entries, date = new Date(2026, 0, 1)) {
  const dosTime = (date.getHours() << 11) | (date.getMinutes() << 5) | Math.floor(date.getSeconds() / 2);
  const dosDate = ((date.getFullYear() - 1980) << 9) | ((date.getMonth() + 1) << 5) | date.getDate();
  const chunks = [];
  const central = [];
  let offset = 0;
  for (const entry of entries) {
    const name = encoder.encode(entry.name);
    const crc = crc32(entry.bytes);
    const local = new DataView(new ArrayBuffer(30));
    local.setUint32(0, 0x04034b50, true);
    local.setUint16(4, 20, true);
    local.setUint16(6, 0x0800, true); // UTF-8 names
    local.setUint16(8, 0, true); // stored
    local.setUint16(10, dosTime, true);
    local.setUint16(12, dosDate, true);
    local.setUint32(14, crc, true);
    local.setUint32(18, entry.bytes.length, true);
    local.setUint32(22, entry.bytes.length, true);
    local.setUint16(26, name.length, true);
    local.setUint16(28, 0, true);
    chunks.push(new Uint8Array(local.buffer), name, entry.bytes);
    const record = new DataView(new ArrayBuffer(46));
    record.setUint32(0, 0x02014b50, true);
    record.setUint16(4, 20, true);
    record.setUint16(6, 20, true);
    record.setUint16(8, 0x0800, true);
    record.setUint16(10, 0, true);
    record.setUint16(12, dosTime, true);
    record.setUint16(14, dosDate, true);
    record.setUint32(16, crc, true);
    record.setUint32(20, entry.bytes.length, true);
    record.setUint32(24, entry.bytes.length, true);
    record.setUint16(28, name.length, true);
    record.setUint32(42, offset, true);
    central.push(new Uint8Array(record.buffer), name);
    offset += 30 + name.length + entry.bytes.length;
  }
  const centralSize = central.reduce((sum, part) => sum + part.length, 0);
  const end = new DataView(new ArrayBuffer(22));
  end.setUint32(0, 0x06054b50, true);
  end.setUint16(8, entries.length, true);
  end.setUint16(10, entries.length, true);
  end.setUint32(12, centralSize, true);
  end.setUint32(16, offset, true);
  const parts = [...chunks, ...central, new Uint8Array(end.buffer)];
  const out = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

/**
 * The finished pack: a zip holding one folder named after the pack id, with pack.json and the
 * images, or the problems that stop it.
 * @param {PackInput} input
 * @returns {{ problems: PackProblem[], id: string, manifest: object | null, zip: Uint8Array | null }}
 */
export function exportPack(input) {
  const { problems, manifest, id } = buildManifest(input);
  if (!manifest) return { problems, id, manifest: null, zip: null };
  const json = encoder.encode(JSON.stringify(manifest, null, 2) + "\n");
  const refused = appReadsManifest(json);
  if (refused) return { problems: [{ where: "pack", field: "manifest", code: refused }], id, manifest: null, zip: null };
  const entries = [{ name: `${id}/pack.json`, bytes: json }, ...input.stickers.map((s) => ({ name: `${id}/${s.file}`, bytes: s.bytes }))];
  return { problems: [], id, manifest, zip: zip(entries) };
}
