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
export function previewFileBytes(fileName) {
  const extension = fileName.split(".").pop()?.toLowerCase() ?? "";
  if (extension === "gif") return fixtureBytes("R0lGODlhQAAwAIEAAPAoPAAAAAAAAAAAACH/C05FVFNDQVBFMi4wAwEAAAAh+QQIFAAAACwAAAAAQAAwAAAIWgABCBxIsKDBgwgTKlzIsKHDhxAjSpxIsaLFixgzatzIsaPHjyBDihxJsqTJkyhTqlzJsqXLlzBjypxJs6bNmzhz6tzJs6fPn0CDCh1KtKjRo0iTKl3KtGnRgAAh+QQIFAAAACwAAAAAQAAwAIEeZPAAAAAAAAAAAAAIWgABCBxIsKDBgwgTKlzIsKHDhxAjSpxIsaLFixgzatzIsaPHjyBDihxJsqTJkyhTqlzJsqXLlzBjypxJs6bNmzhz6tzJs6fPn0CDCh1KtKjRo0iTKl3KtGnRgAA7");
  if (extension === "webp") return fixtureBytes("UklGRiQAAABXRUJQVlA4TBcAAAAvP8ALAAdQ33qUrP8BICH8Xy9G9D/1AwA=");
  if (["png", "jpg", "jpeg"].includes(extension)) return toBuffer(previewPng(fileName));
  if (["wav", "mp3", "ogg", "opus"].includes(extension)) return toBuffer(previewWav());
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

export function previewThumbnail(fileName, bytes) {
  if (bytes > 8 * 1_048_576 || !/\.(png|jpe?g)$/i.test(fileName)) return null;
  return { bytesBase64: btoa(String.fromCharCode(...previewPng(fileName, 128, 80))),
    mimeType: "image/png", width: 128, height: 80 };
}

export function previewSafety(fileName) {
  const extension = fileName.split(".").pop()?.toLowerCase() ?? "";
  const detectedType = ["gif", "webp"].includes(extension) ? extension
    : ["png", "jpg", "jpeg"].includes(extension) ? "png"
      : ["wav", "mp3", "ogg", "opus"].includes(extension) ? "audio"
        : ["txt", "md", "ts", "rs", "json"].includes(extension) ? "text" : "unknown";
  return { detectedType, dangerous: false, mismatch: false, previewAllowed: detectedType !== "unknown" };
}
