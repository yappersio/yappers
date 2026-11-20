// The bytes the preview backend hands to the attachment viewer
// (`scoped_preview_attachment`): a deterministic picture, a short tone, or a
// canned source text, chosen from the attachment's file name. Nothing is read
// from disk and nothing needs a DOM, so the same module serves the browser
// preview and the Node tests. The PNG is encoded uncompressed (stored deflate
// blocks) so no compressor is needed.

const TEXT = new TextEncoder();

/** The sample sources, by extension. */
const SAMPLES = {
  ts: [
    "// Kamakura route planner: the stops in the order the crew walks them.",
    "import { minutesBetween, type Stop } from \"./schedule\";",
    "",
    "export interface Leg {",
    "  from: Stop;",
    "  to: Stop;",
    "  walkMinutes: number;",
    "}",
    "",
    "const SPEED_M_PER_MIN = 80;",
    "",
    "/** Turns an ordered list of stops into the legs between them. */",
    "export function planLegs(stops: readonly Stop[]): Leg[] {",
    "  const legs: Leg[] = [];",
    "  for (let index = 1; index < stops.length; index += 1) {",
    "    const from = stops[index - 1]!;",
    "    const to = stops[index]!;",
    "    legs.push({ from, to, walkMinutes: Math.ceil(distance(from, to) / SPEED_M_PER_MIN) });",
    "  }",
    "  return legs;",
    "}",
    "",
    "function distance(a: Stop, b: Stop): number {",
    "  const dx = a.x - b.x;",
    "  const dy = a.y - b.y;",
    "  return Math.hypot(dx, dy);",
    "}",
    "",
    "export function summary(legs: readonly Leg[]): string {",
    "  const total = legs.reduce((sum, leg) => sum + leg.walkMinutes, 0);",
    "  return `${legs.length} legs, about ${total} minutes on foot (${minutesBetween(0, total)})`;",
    "}",
    "",
  ].join("\n"),
  rs: [
    "//! Reads the timetable of the Shonan-Shinjuku line.",
    "use std::collections::BTreeMap;",
    "",
    "#[derive(Debug, Clone)]",
    "pub struct Departure {",
    "    pub minute: u16,",
    "    pub platform: &'static str,",
    "}",
    "",
    "pub fn next_after(table: &BTreeMap<u16, Departure>, now: u16) -> Option<&Departure> {",
    "    // The first departure at or after `now`, if the day has one left.",
    "    table.range(now..).next().map(|(_, departure)| departure)",
    "}",
    "",
    "fn main() {",
    "    let mut table = BTreeMap::new();",
    "    table.insert(492, Departure { minute: 492, platform: \"7\" });",
    "    match next_after(&table, 480) {",
    "        Some(d) => println!(\"8:{:02} from platform {}\", d.minute % 60, d.platform),",
    "        None => println!(\"no more trains today\"),",
    "    }",
    "}",
    "",
  ].join("\n"),
  md: [
    "# Kamakura on Saturday",
    "",
    "Meet at the **south exit** of Shinjuku at *8:00*, train at 8:12.",
    "",
    "- Great Buddha first",
    "- Hase-dera by lunch",
    "- Komachi-dori for snacks",
    "",
    "> Bring sunscreen. Kenji, that means you.",
    "",
    "See the [map](https://example.com/kamakura) for the walking route.",
    "",
  ].join("\n"),
  json: JSON.stringify(
    { trip: "Kamakura", crew: ["Aiko", "Kenji", "Sofia", "Deniz"], train: { line: "Shonan-Shinjuku", at: "08:12" } },
    null,
    2,
  ),
  txt: ["Packing list", "", "- Suica card", "- Sunscreen", "- Film (Portra 400)", "- Umbrella, just in case", ""].join("\n"),
};

function sampleText(fileName) {
  const extension = fileName.split(".").pop()?.toLowerCase() ?? "";
  return SAMPLES[extension] ?? `Preview of ${fileName}\n`;
}

function toBuffer(bytes) {
  return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
}

let crcTable = null;

function crc32(bytes) {
  if (crcTable === null) {
    crcTable = new Uint32Array(256);
    for (let index = 0; index < 256; index += 1) {
      let value = index;
      for (let bit = 0; bit < 8; bit += 1) value = value & 1 ? 0xedb88320 ^ (value >>> 1) : value >>> 1;
      crcTable[index] = value >>> 0;
    }
  }
  let crc = 0xffffffff;
  for (const byte of bytes) crc = crcTable[(crc ^ byte) & 0xff] ^ (crc >>> 8);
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

function chunk(type, data) {
  const out = new Uint8Array(12 + data.length);
  const view = new DataView(out.buffer);
  view.setUint32(0, data.length);
  out.set(TEXT.encode(type), 4);
  out.set(data, 8);
  view.setUint32(8 + data.length, crc32(out.subarray(4, 8 + data.length)));
  return out;
}

/** A zlib stream of stored (uncompressed) deflate blocks. */
function stored(raw) {
  const blocks = Math.ceil(raw.length / 65_535);
  const out = new Uint8Array(2 + raw.length + blocks * 5 + 4);
  const view = new DataView(out.buffer);
  out[0] = 0x78;
  out[1] = 0x01;
  let at = 2;
  for (let index = 0; index < blocks; index += 1) {
    const part = raw.subarray(index * 65_535, (index + 1) * 65_535);
    out[at] = index === blocks - 1 ? 1 : 0;
    view.setUint16(at + 1, part.length, true);
    view.setUint16(at + 3, ~part.length & 0xffff, true);
    out.set(part, at + 5);
    at += 5 + part.length;
  }
  view.setUint32(at, adler32(raw));
  return out;
}

function hash(text) {
  let value = 2166136261;
  for (const character of text) value = Math.imul(value ^ character.codePointAt(0), 16777619) >>> 0;
  return value;
}

/** A dusk scene (sky, sun, two ridges, water) of `width` x `height`, tinted by the file name. */
export function previewPng(fileName, width = 480, height = 300) {
  const seed = hash(fileName);
  const tint = (seed % 60) - 30;
  const raw = new Uint8Array(height * (1 + width * 3));
  const sunX = width * (0.3 + ((seed >>> 8) % 40) / 100);
  const sunY = height * 0.42;
  for (let y = 0; y < height; y += 1) {
    const row = y * (1 + width * 3);
    raw[row] = 0;
    for (let x = 0; x < width; x += 1) {
      const t = y / height;
      let r = 255 - 120 * t + tint;
      let g = 170 + 40 * (1 - t) - 60 * t;
      let b = 120 + 130 * t;
      const dx = x - sunX;
      const dy = y - sunY;
      if (dx * dx + dy * dy < 34 * 34) {
        r = 255;
        g = 236;
        b = 190;
      }
      const far = height * 0.58 + 22 * Math.sin(x / 41 + (seed % 7)) + 10 * Math.sin(x / 13);
      const near = height * 0.7 + 16 * Math.sin(x / 67 + 2) + 6 * Math.sin(x / 9);
      if (y > far) [r, g, b] = [70 + tint / 2, 78, 120];
      if (y > near) [r, g, b] = [36, 46, 82];
      if (y > height * 0.86) [r, g, b] = [30 + 12 * Math.sin(x / 5 + y), 60, 110];
      const at = row + 1 + x * 3;
      raw[at] = Math.max(0, Math.min(255, r));
      raw[at + 1] = Math.max(0, Math.min(255, g));
      raw[at + 2] = Math.max(0, Math.min(255, b));
    }
  }
  const header = new Uint8Array(13);
  const view = new DataView(header.buffer);
  view.setUint32(0, width);
  view.setUint32(4, height);
  header.set([8, 2, 0, 0, 0], 8);
  const parts = [
    Uint8Array.of(0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a),
    chunk("IHDR", header),
    chunk("IDAT", stored(raw)),
    chunk("IEND", new Uint8Array(0)),
  ];
  const png = new Uint8Array(parts.reduce((total, part) => total + part.length, 0));
  let at = 0;
  for (const part of parts) {
    png.set(part, at);
    at += part.length;
  }
  return png;
}

/** Three seconds of a soft A4 (8-bit mono, 8 kHz) in a WAV container. */
export function previewWav() {
  const rate = 8_000;
  const samples = rate * 3;
  const wav = new Uint8Array(44 + samples);
  const view = new DataView(wav.buffer);
  wav.set(TEXT.encode("RIFF"), 0);
  view.setUint32(4, 36 + samples, true);
  wav.set(TEXT.encode("WAVEfmt "), 8);
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, rate, true);
  view.setUint32(28, rate, true);
  view.setUint16(32, 1, true);
  view.setUint16(34, 8, true);
  wav.set(TEXT.encode("data"), 36);
  view.setUint32(40, samples, true);
  for (let index = 0; index < samples; index += 1) {
    const fade = Math.min(1, index / 800, (samples - index) / 800);
    wav[44 + index] = Math.round(128 + 60 * fade * Math.sin((2 * Math.PI * 440 * index) / rate));
  }
  return wav;
}

/** The plaintext the preview command answers for an attachment named `fileName`, as an ArrayBuffer. */
/** A two-second 160x90 VP8 clip (a block crossing a blue field), so the viewer's video player has
 * something to play; every video name gets it. */
const PREVIEW_CLIP_WEBM =
  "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" +
  "CBxTu2uNu4uzgQC3hveBAfGB1A==";

export function previewFileBytes(fileName) {
  const extension = fileName.split(".").pop()?.toLowerCase() ?? "";
  if (fileName === "sticker.webp") return toBuffer(previewPng(fileName, 96, 96));
  if (extension === "gif") return fixtureBytes("R0lGODlhQAAwAIEAAPAoPAAAAAAAAAAAACH/C05FVFNDQVBFMi4wAwEAAAAh+QQIFAAAACwAAAAAQAAwAAAIWgABCBxIsKDBgwgTKlzIsKHDhxAjSpxIsaLFixgzatzIsaPHjyBDihxJsqTJkyhTqlzJsqXLlzBjypxJs6bNmzhz6tzJs6fPn0CDCh1KtKjRo0iTKl3KtGnRgAAh+QQIFAAAACwAAAAAQAAwAIEeZPAAAAAAAAAAAAAIWgABCBxIsKDBgwgTKlzIsKHDhxAjSpxIsaLFixgzatzIsaPHjyBDihxJsqTJkyhTqlzJsqXLlzBjypxJs6bNmzhz6tzJs6fPn0CDCh1KtKjRo0iTKl3KtGnRgAA7");
  if (extension === "webp") return fixtureBytes("UklGRiQAAABXRUJQVlA4TBcAAAAvP8ALAAdQ33qUrP8BICH8Xy9G9D/1AwA=");
  if (["png", "jpg", "jpeg"].includes(extension)) return toBuffer(previewPng(fileName));
  if (["wav", "mp3", "ogg", "opus"].includes(extension)) return toBuffer(previewWav());
  if (["webm", "mp4", "mov"].includes(extension)) return fixtureBytes(PREVIEW_CLIP_WEBM);
  return toBuffer(TEXT.encode(sampleText(fileName)));
}

function fixtureBytes(base64) {
  return Uint8Array.from(atob(base64), (character) => character.charCodeAt(0)).buffer;
}

/** Dev-only generated samples: these are not native validation/security claims. */
export function previewBoundedImage(fileName, bytes) {
  if (bytes > 8 * 1_048_576 || !/\.(gif|webp)$/i.test(fileName)) return null;
  return previewFileBytes(fileName);
}

/**
 * The native thumbnail of an image (hub-app's `attachment_thumbnail`): at most 256 px along its
 * longer edge, never upscaled. A name carrying `<w>x<h>` (`strip-1800x90.png`) gives the source's
 * size, so the preview shows small, wide and tall pictures; any other is a 1600 x 1000 photo.
 */
export function previewThumbnail(fileName, bytes) {
  if (bytes > 8 * 1_048_576 || !/\.(png|jpe?g|jpe|jfif|pjpeg)$/i.test(fileName)) return null;
  const named = /(\d+)x(\d+)/.exec(fileName);
  const [sourceWidth, sourceHeight] = named === null ? [1_600, 1_000] : [Number(named[1]), Number(named[2])];
  const scale = Math.min(1, 256 / sourceWidth, 256 / sourceHeight);
  const width = Math.max(1, Math.round(sourceWidth * scale));
  const height = Math.max(1, Math.round(sourceHeight * scale));
  const png = previewPng(fileName, width, height);
  let binary = "";
  // In slices: one call spreading a whole picture's bytes would pass too many arguments.
  for (let at = 0; at < png.length; at += 8_192) binary += String.fromCharCode(...png.subarray(at, at + 8_192));
  return { bytesBase64: btoa(binary), mimeType: "image/png", width, height };
}

export function previewSafety(fileName) {
  const extension = fileName.split(".").pop()?.toLowerCase() ?? "";
  const detectedType = ["gif", "webp"].includes(extension) ? extension
    : ["png", "jpg", "jpeg", "jpe", "jfif", "pjpeg"].includes(extension) ? "png"
      : ["wav", "mp3", "ogg", "opus"].includes(extension) ? "audio"
        : ["webm", "mp4", "mov"].includes(extension) ? "video"
          : ["txt", "md", "ts", "rs", "json"].includes(extension) ? "text" : "unknown";
  return { detectedType, dangerous: false, mismatch: false, previewAllowed: detectedType !== "unknown", archiveRisky: false };
}
