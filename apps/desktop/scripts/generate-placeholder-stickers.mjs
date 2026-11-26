#!/usr/bin/env node
// Writes the PLACEHOLDER built-in sticker pack `yappers-test`: four tiny
// animated WebPs (a bouncing, a pulsing, a sliding and a blinking dot) so the
// built-in pack pipeline is testable end to end. This is placeholder art, to
// be replaced by a real pack; it carries no meaning beyond "the pipeline
// works". Run: `node scripts/generate-placeholder-stickers.mjs`.
//
// No image library is needed: each frame is a small lossless VP8L bitstream
// written here (no transforms, no colour cache, one prefix-code group, and
// backward references to the pixel on the left or above), wrapped in the
// animated WebP container (VP8X + ANIM + one ANMF per frame).

import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const PACK_DIR = join(here, "..", "src", "assets", "stickers", "yappers-test");

const SIDE = 128;
const FRAMES = 16;
const FRAME_MS = 60;

// ---------------------------------------------------------------- bit writer

class BitWriter {
  constructor() {
    this.bytes = [];
    this.acc = 0;
    this.used = 0;
  }
  /** Writes `count` bits of `value`, least significant first (VP8L order). */
  bits(value, count) {
    for (let index = 0; index < count; index += 1) {
      this.acc |= ((value >>> index) & 1) << this.used;
      this.used += 1;
      if (this.used === 8) {
        this.bytes.push(this.acc);
        this.acc = 0;
        this.used = 0;
      }
    }
  }
  /** Writes a prefix code: its bits from the most significant down. */
  code(code, length) {
    for (let index = length - 1; index >= 0; index -= 1) this.bits((code >>> index) & 1, 1);
  }
  finish() {
    if (this.used > 0) this.bytes.push(this.acc);
    return Uint8Array.from(this.bytes);
  }
}

// ------------------------------------------------------------- prefix codes

/** Huffman code lengths for `counts`, each at most `limit` bits. */
function codeLengths(counts, limit) {
  let scaled = counts.slice();
  for (;;) {
    const nodes = [];
    scaled.forEach((count, symbol) => {
      if (count > 0) nodes.push({ weight: count, symbols: [symbol] });
    });
    const lengths = new Array(counts.length).fill(0);
    if (nodes.length === 1) {
      lengths[nodes[0].symbols[0]] = 1;
      return lengths;
    }
    while (nodes.length > 1) {
      nodes.sort((left, right) => left.weight - right.weight);
      const [a, b] = nodes.splice(0, 2);
      for (const symbol of [...a.symbols, ...b.symbols]) lengths[symbol] += 1;
      nodes.push({ weight: a.weight + b.weight, symbols: [...a.symbols, ...b.symbols] });
    }
    if (Math.max(...lengths) <= limit) return lengths;
    // Flatten the distribution and try again.
    scaled = scaled.map((count) => (count > 0 ? Math.max(1, count >> 1) : 0));
  }
}

/** Canonical codes for `lengths` (shorter first, then by symbol). */
function canonicalCodes(lengths) {
  const codes = new Array(lengths.length).fill(0);
  const order = lengths
    .map((length, symbol) => ({ length, symbol }))
    .filter((entry) => entry.length > 0)
    .sort((left, right) => left.length - right.length || left.symbol - right.symbol);
  let code = 0;
  let previous = order.length > 0 ? order[0].length : 0;
  for (const entry of order) {
    code <<= entry.length - previous;
    previous = entry.length;
    codes[entry.symbol] = code;
    code += 1;
  }
  return codes;
}

const CODE_LENGTH_ORDER = [17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/**
 * Writes the prefix code for one alphabet and answers its `{ lengths, codes }`.
 * One or two used symbols below 256 use the simple form; anything else the
 * normal form, its lengths run-length coded with symbols 0-15, 17 and 18.
 */
function writeCode(writer, counts) {
  const used = counts.map((count, symbol) => (count > 0 ? symbol : -1)).filter((symbol) => symbol >= 0);
  if (used.length === 0) used.push(0);
  if (used.length <= 2 && used.every((symbol) => symbol < 256)) {
    writer.bits(1, 1);
    writer.bits(used.length - 1, 1);
    const wide = used[0] > 1;
    writer.bits(wide ? 1 : 0, 1);
    writer.bits(used[0], wide ? 8 : 1);
    if (used.length === 2) writer.bits(used[1], 8);
    const lengths = new Array(counts.length).fill(0);
    const codes = new Array(counts.length).fill(0);
    if (used.length === 2) {
      lengths[used[0]] = 1;
      lengths[used[1]] = 1;
      codes[used[1]] = 1;
    }
    return { lengths, codes };
  }
  const lengths = codeLengths(counts, 15);
  // The run-length coded lengths.
  const tokens = [];
  for (let index = 0; index < lengths.length; ) {
    if (lengths[index] === 0) {
      let run = 1;
      while (index + run < lengths.length && lengths[index + run] === 0 && run < 138) run += 1;
      if (run >= 11) tokens.push({ symbol: 18, extra: run - 11, extraBits: 7 });
      else if (run >= 3) tokens.push({ symbol: 17, extra: run - 3, extraBits: 3 });
      else for (let step = 0; step < run; step += 1) tokens.push({ symbol: 0, extra: 0, extraBits: 0 });
      index += run;
    } else {
      tokens.push({ symbol: lengths[index], extra: 0, extraBits: 0 });
      index += 1;
    }
  }
  const tokenCounts = new Array(19).fill(0);
  for (const token of tokens) tokenCounts[token.symbol] += 1;
  // A code-length code needs two symbols to be a complete tree.
  if (tokenCounts.filter((count) => count > 0).length === 1) {
    tokenCounts[tokenCounts[0] > 0 ? 1 : 0] = 1;
  }
  const tokenLengths = codeLengths(tokenCounts, 7);
  const tokenCodes = canonicalCodes(tokenLengths);
  let written = CODE_LENGTH_ORDER.length;
  while (written > 4 && tokenLengths[CODE_LENGTH_ORDER[written - 1]] === 0) written -= 1;
  writer.bits(0, 1);
  writer.bits(written - 4, 4);
  for (let index = 0; index < written; index += 1) writer.bits(tokenLengths[CODE_LENGTH_ORDER[index]], 3);
  writer.bits(0, 1); // every symbol of the alphabet is coded
  for (const token of tokens) {
    writer.code(tokenCodes[token.symbol], tokenLengths[token.symbol]);
    if (token.extraBits > 0) writer.bits(token.extra, token.extraBits);
  }
  return { lengths, codes: canonicalCodes(lengths) };
}

/** VP8L's prefix coding of a length or distance value (1-based). */
function prefixOf(value) {
  const v = value - 1;
  if (v < 4) return { prefix: v, extraBits: 0, extra: 0 };
  const high = 31 - Math.clz32(v);
  const second = (v >>> (high - 1)) & 1;
  const extraBits = high - 1;
  return { prefix: 2 * high + second, extraBits, extra: v & ((1 << extraBits) - 1) };
}

// ------------------------------------------------------------- VP8L encoder

/** One lossless VP8L bitstream for `pixels` (ARGB u32s, row-major). */
function encodeVp8l(pixels, width, height) {
  // Greedy LZ77 against the pixel on the left (distance code 2) and the
  // pixel above (distance code 1).
  const symbols = [];
  for (let index = 0; index < pixels.length; ) {
    const run = (distance) => {
      if (index < distance) return 0;
      let length = 0;
      while (index + length < pixels.length && length < 4096
        && pixels[index + length] === pixels[index + length - distance]) length += 1;
      return length;
    };
    const left = run(1);
    const above = run(width);
    const best = Math.max(left, above);
    if (best >= 3) {
      symbols.push({ copy: best, distanceCode: above >= left ? 1 : 2 });
      index += best;
    } else {
      symbols.push({ pixel: pixels[index] });
      index += 1;
    }
  }
  const green = new Array(256 + 24).fill(0);
  const red = new Array(256).fill(0);
  const blue = new Array(256).fill(0);
  const alpha = new Array(256).fill(0);
  const distance = new Array(40).fill(0);
  for (const symbol of symbols) {
    if (symbol.pixel !== undefined) {
      const p = symbol.pixel;
      green[(p >>> 8) & 0xff] += 1;
      red[(p >>> 16) & 0xff] += 1;
      blue[p & 0xff] += 1;
      alpha[(p >>> 24) & 0xff] += 1;
    } else {
      green[256 + prefixOf(symbol.copy).prefix] += 1;
      distance[prefixOf(symbol.distanceCode).prefix] += 1;
    }
  }
  const writer = new BitWriter();
  writer.bits(0x2f, 8);
  writer.bits(width - 1, 14);
  writer.bits(height - 1, 14);
  writer.bits(1, 1); // alpha is used
  writer.bits(0, 3); // version 0
  writer.bits(0, 1); // no transform
  writer.bits(0, 1); // no colour cache
  writer.bits(0, 1); // no meta prefix codes
  const codes = [green, red, blue, alpha, distance].map((counts) => writeCode(writer, counts));
  const [g, r, b, a, d] = codes;
  for (const symbol of symbols) {
    if (symbol.pixel !== undefined) {
      const p = symbol.pixel;
      const gs = (p >>> 8) & 0xff;
      const rs = (p >>> 16) & 0xff;
      const bs = p & 0xff;
      const as = (p >>> 24) & 0xff;
      writer.code(g.codes[gs], g.lengths[gs]);
      writer.code(r.codes[rs], r.lengths[rs]);
      writer.code(b.codes[bs], b.lengths[bs]);
      writer.code(a.codes[as], a.lengths[as]);
    } else {
      const length = prefixOf(symbol.copy);
      writer.code(g.codes[256 + length.prefix], g.lengths[256 + length.prefix]);
      writer.bits(length.extra, length.extraBits);
      const dist = prefixOf(symbol.distanceCode);
      writer.code(d.codes[dist.prefix], d.lengths[dist.prefix]);
      writer.bits(dist.extra, dist.extraBits);
    }
  }
  return writer.finish();
}

// ------------------------------------------------------------ WebP container

function le(value, bytes) {
  return Array.from({ length: bytes }, (_, index) => (value >>> (8 * index)) & 0xff);
}

function chunk(fourcc, payload) {
  const out = [...Buffer.from(fourcc, "latin1"), ...le(payload.length, 4), ...payload];
  if (payload.length % 2 === 1) out.push(0);
  return out;
}

function animatedWebp(frames, width, height, frameMs) {
  const vp8x = [0x10 | 0x02, 0, 0, 0, ...le(width - 1, 3), ...le(height - 1, 3)];
  const body = [...Buffer.from("WEBP", "latin1"), ...chunk("VP8X", vp8x), ...chunk("ANIM", [0, 0, 0, 0, 0, 0])];
  for (const pixels of frames) {
    const header = [...le(0, 3), ...le(0, 3), ...le(width - 1, 3), ...le(height - 1, 3), ...le(frameMs, 3), 0x02];
    body.push(...chunk("ANMF", [...header, ...chunk("VP8L", [...encodeVp8l(pixels, width, height)])]));
  }
  return Uint8Array.from([...Buffer.from("RIFF", "latin1"), ...le(body.length, 4), ...body]);
}

// ------------------------------------------------------------------- drawing

const CLEAR = 0x00000000;
const FILL = 0xff7c5cff;
const RIM = 0xff3b2a99;

/** A frame with one dot at (`cx`, `cy`) of radius `radius`, no smoothing. */
function dotFrame(cx, cy, radius) {
  const pixels = new Uint32Array(SIDE * SIDE).fill(CLEAR);
  for (let y = 0; y < SIDE; y += 1) {
    for (let x = 0; x < SIDE; x += 1) {
      const distance = Math.hypot(x + 0.5 - cx, y + 0.5 - cy);
      if (distance <= radius) pixels[y * SIDE + x] = distance > radius - 4 ? RIM : FILL;
    }
  }
  return Array.from(pixels, (value) => value >>> 0);
}

const center = SIDE / 2;
const STICKERS = [
  {
    file: "bounce.webp",
    title: "Bounce",
    emoji: ["⬆️", "🏀"],
    frame: (t) => dotFrame(center, 100 - 64 * Math.abs(Math.sin(Math.PI * t)), 22),
  },
  {
    file: "pulse.webp",
    title: "Pulse",
    emoji: ["💓", "✨"],
    frame: (t) => dotFrame(center, center, 22 + 16 * Math.sin(Math.PI * t)),
  },
  {
    file: "slide.webp",
    title: "Slide",
    emoji: ["👋", "➡️"],
    frame: (t) => dotFrame(center + 36 * Math.sin(2 * Math.PI * t), center, 22),
  },
  {
    file: "blink.webp",
    title: "Blink",
    emoji: ["😉", "👀"],
    frame: (t) => dotFrame(center, center, t < 0.5 ? 34 : 18),
  },
];

const pack = {
  version: 1,
  id: "yappers-test",
  placeholder: true,
  title: {
    en: "Test dots (placeholder)",
    tr: "Test noktaları (geçici)",
    de: "Testpunkte (Platzhalter)",
    es: "Puntos de prueba (provisional)",
    fr: "Points de test (provisoire)",
    "pt-BR": "Pontos de teste (provisório)",
  },
  author: "Yappers",
  license: "CC0-1.0",
  cover: STICKERS[0].file,
  stickers: STICKERS.map(({ file, title, emoji }) => ({ file, title, emoji })),
};

mkdirSync(PACK_DIR, { recursive: true });
for (const sticker of STICKERS) {
  const frames = Array.from({ length: FRAMES }, (_, index) => sticker.frame(index / FRAMES));
  const bytes = animatedWebp(frames, SIDE, SIDE, FRAME_MS);
  writeFileSync(join(PACK_DIR, sticker.file), bytes);
  console.log(`${sticker.file}: ${bytes.length} bytes`);
}
writeFileSync(join(PACK_DIR, "pack.json"), `${JSON.stringify(pack, null, 2)}\n`);
