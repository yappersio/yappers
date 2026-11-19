#!/usr/bin/env node
// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Draw the two sample app icons without an image dependency. Run it after
// changing a color or shape: node tools/webxdc-samples/make-icons.mjs

import { deflateSync } from "node:zlib";
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const OUTPUT = 256;
const SCALE = 2;
const SIZE = OUTPUT * SCALE;

function crc32(bytes) {
  let crc = 0xffffffff;
  for (const byte of bytes) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function chunk(type, body) {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(body.length);
  const name = Buffer.from(type, "ascii");
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([name, body])));
  return Buffer.concat([length, name, body, crc]);
}

function encodePng(width, height, pixels) {
  const stride = width * 4;
  const raw = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y += 1) {
    raw[y * (stride + 1)] = 0;
    pixels.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride);
  }
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header[8] = 8;
  header[9] = 6;
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(raw, { level: 9 })),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

class Canvas {
  constructor(size) {
    this.size = size;
    this.pixels = Buffer.alloc(size * size * 4);
  }

  blend(x, y, [r, g, b, a]) {
    if (x < 0 || y < 0 || x >= this.size || y >= this.size) return;
    const index = (y * this.size + x) * 4;
    const alpha = a / 255;
    this.pixels[index] = Math.round(r * alpha + this.pixels[index] * (1 - alpha));
    this.pixels[index + 1] = Math.round(g * alpha + this.pixels[index + 1] * (1 - alpha));
    this.pixels[index + 2] = Math.round(b * alpha + this.pixels[index + 2] * (1 - alpha));
    this.pixels[index + 3] = 255;
  }

  rect(x, y, width, height, color) {
    for (let py = Math.round(y); py < Math.round(y + height); py += 1) {
      for (let px = Math.round(x); px < Math.round(x + width); px += 1) {
        this.blend(px, py, color);
      }
    }
  }

  roundRect(x, y, width, height, radius, color) {
    const inside = (px, py) => {
      const nearestX = Math.max(x + radius, Math.min(px, x + width - radius));
      const nearestY = Math.max(y + radius, Math.min(py, y + height - radius));
      const dx = px - nearestX;
      const dy = py - nearestY;
      return dx * dx + dy * dy <= radius * radius;
    };
    for (let py = Math.floor(y); py < Math.ceil(y + height); py += 1) {
      for (let px = Math.floor(x); px < Math.ceil(x + width); px += 1) {
        if (inside(px + 0.5, py + 0.5)) this.blend(px, py, color);
      }
    }
  }

  circle(cx, cy, radius, thickness, color) {
    const outer = radius + thickness / 2;
    const inner = radius - thickness / 2;
    for (let py = Math.floor(cy - outer); py <= Math.ceil(cy + outer); py += 1) {
      for (let px = Math.floor(cx - outer); px <= Math.ceil(cx + outer); px += 1) {
        const distance = Math.hypot(px + 0.5 - cx, py + 0.5 - cy);
        if (distance <= outer && distance >= inner) this.blend(px, py, color);
      }
    }
  }

  line(x0, y0, x1, y1, thickness, color) {
    const half = thickness / 2;
    const minX = Math.floor(Math.min(x0, x1) - half);
    const maxX = Math.ceil(Math.max(x0, x1) + half);
    const minY = Math.floor(Math.min(y0, y1) - half);
    const maxY = Math.ceil(Math.max(y0, y1) + half);
    const dx = x1 - x0;
    const dy = y1 - y0;
    const length = dx * dx + dy * dy;
    for (let py = minY; py <= maxY; py += 1) {
      for (let px = minX; px <= maxX; px += 1) {
        const t = length === 0 ? 0 : Math.max(0, Math.min(1, ((px + 0.5 - x0) * dx + (py + 0.5 - y0) * dy) / length));
        const distance = Math.hypot(px + 0.5 - (x0 + t * dx), py + 0.5 - (y0 + t * dy));
        if (distance <= half) this.blend(px, py, color);
      }
    }
  }
}

function downsample(canvas) {
  const output = Buffer.alloc(OUTPUT * OUTPUT * 4);
  for (let y = 0; y < OUTPUT; y += 1) {
    for (let x = 0; x < OUTPUT; x += 1) {
      const sums = [0, 0, 0, 0];
      for (let sy = 0; sy < SCALE; sy += 1) {
        for (let sx = 0; sx < SCALE; sx += 1) {
          const index = ((y * SCALE + sy) * SIZE + (x * SCALE + sx)) * 4;
          for (let channel = 0; channel < 4; channel += 1) {
            sums[channel] += canvas.pixels[index + channel];
          }
        }
      }
      const index = (y * OUTPUT + x) * 4;
      for (let channel = 0; channel < 4; channel += 1) {
        output[index + channel] = Math.round(sums[channel] / (SCALE * SCALE));
      }
    }
  }
  return output;
}

function checklistIcon() {
  const canvas = new Canvas(SIZE);
  const green = [31, 111, 74, 255];
  const white = [255, 255, 255, 255];
  canvas.roundRect(0, 0, SIZE, SIZE, 112, green);
  const rows = [140, 236, 332];
  for (let row = 0; row < rows.length; row += 1) {
    const y = rows[row];
    canvas.roundRect(104, y, 64, 64, 14, white);
    canvas.roundRect(112, y + 8, 48, 48, 9, green);
    if (row < 2) {
      canvas.line(122, y + 32, 134, y + 46, 10, white);
      canvas.line(134, y + 46, 152, y + 18, 10, white);
    }
    canvas.roundRect(200, y + 24, row === 2 ? 150 : 210, 16, 8, white);
  }
  return encodePng(OUTPUT, OUTPUT, downsample(canvas));
}

function ticTacToeIcon() {
  const canvas = new Canvas(SIZE);
  const blue = [31, 58, 111, 255];
  const white = [255, 255, 255, 255];
  const orange = [213, 106, 63, 255];
  const teal = [59, 156, 146, 255];
  canvas.roundRect(0, 0, SIZE, SIZE, 112, blue);
  const line = 12;
  canvas.rect(171 - line / 2, 56, line, 400, white);
  canvas.rect(341 - line / 2, 56, line, 400, white);
  canvas.rect(56, 171 - line / 2, 400, line, white);
  canvas.rect(56, 341 - line / 2, 400, line, white);
  canvas.line(94, 94, 158, 158, 18, orange);
  canvas.line(158, 94, 94, 158, 18, orange);
  canvas.circle(256, 256, 48, 18, teal);
  canvas.line(354, 354, 418, 418, 18, orange);
  canvas.line(418, 354, 354, 418, 18, orange);
  return encodePng(OUTPUT, OUTPUT, downsample(canvas));
}

const here = dirname(fileURLToPath(import.meta.url));
const samples = join(here, "..", "..", "apps", "webxdc-samples");
writeFileSync(join(samples, "checklist", "icon.png"), checklistIcon());
writeFileSync(join(samples, "tictactoe", "icon.png"), ticTacToeIcon());
