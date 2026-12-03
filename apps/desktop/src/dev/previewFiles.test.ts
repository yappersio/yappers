import { describe, expect, it } from "vitest";

import { previewFileBytes, previewPng, previewThumbnail, previewWav } from "../../e2e/preview/preview-files.mjs";

function u32(bytes: Uint8Array, at: number): number {
  return new DataView(bytes.buffer, bytes.byteOffset).getUint32(at);
}

/** The PNG's chunks as `[type, length]`, checking each one's CRC on the way. */
function chunks(png: Uint8Array): [string, number][] {
  const found: [string, number][] = [];
  let at = 8;
  while (at < png.length) {
    const length = u32(png, at);
    const type = new TextDecoder().decode(png.subarray(at + 4, at + 8));
    let crc = 0xffffffff;
    for (const byte of png.subarray(at + 4, at + 8 + length)) {
      crc ^= byte;
      for (let bit = 0; bit < 8; bit += 1) crc = crc & 1 ? 0xedb88320 ^ (crc >>> 1) : crc >>> 1;
    }
    expect(u32(png, at + 8 + length), `${type} crc`).toBe((crc ^ 0xffffffff) >>> 0);
    found.push([type, length]);
    at += 12 + length;
  }
  return found;
}

describe("the preview files", () => {
  // The native thumbnail answer is the PNG's raw bytes (`attachmentThumbnailsBridge.ts`), so a
  // preview picture loads in the message column instead of staying a placeholder.
  it("answers a thumbnail as the raw PNG the bridge reads, and nothing for a file that has none", () => {
    const answer: unknown = previewThumbnail("uskudar-evening.jpg", 1_812_007);
    expect(answer).toBeInstanceOf(ArrayBuffer);
    const png = new Uint8Array(answer as ArrayBuffer);
    expect(chunks(png).map(([type]) => type)).toEqual(["IHDR", "IDAT", "IEND"]);
    expect([u32(png, 16), u32(png, 20)]).toEqual([256, 160]);
    expect(u32(new Uint8Array(previewThumbnail("ferry-icon-48x48.png", 2_118)), 16)).toBe(48);
    expect(previewThumbnail("route.pdf", 802_118).byteLength).toBe(0);
  });

  it("draws a valid PNG of the size asked for", () => {
    const png = previewPng("sunset.png", 64, 40);
    expect([...png.subarray(0, 8)]).toEqual([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    const list = chunks(png);
    expect(list.map(([type]) => type)).toEqual(["IHDR", "IDAT", "IEND"]);
    expect(u32(png, 16)).toBe(64);
    expect(u32(png, 20)).toBe(40);
  });

  it("draws the same picture for the same name and another for another name", () => {
    expect(previewPng("a.png", 32, 20)).toEqual(previewPng("a.png", 32, 20));
    expect(previewPng("a.png", 32, 20)).not.toEqual(previewPng("b.png", 32, 20));
  });

  it("makes a three-second mono WAV", () => {
    const wav = previewWav();
    expect(new TextDecoder().decode(wav.subarray(0, 4))).toBe("RIFF");
    expect(new TextDecoder().decode(wav.subarray(8, 16))).toBe("WAVEfmt ");
    expect(wav.length).toBe(44 + 8_000 * 3);
  });

  it("answers bytes by the file's kind: a picture, a tone, or its source text", () => {
    expect(new Uint8Array(previewFileBytes("shot.PNG")).subarray(1, 4)).toEqual(Uint8Array.of(0x50, 0x4e, 0x47));
    expect(new TextDecoder().decode(new Uint8Array(previewFileBytes("bell.wav")).subarray(0, 4))).toBe("RIFF");
    // EBML: a webm the video player can play.
    expect(new Uint8Array(previewFileBytes("harbour-timelapse.webm")).subarray(0, 4)).toEqual(Uint8Array.of(0x1a, 0x45, 0xdf, 0xa3));
    expect(new TextDecoder().decode(previewFileBytes("route-planner.ts"))).toContain("export function planLegs");
    expect(new TextDecoder().decode(previewFileBytes("shonan-line.rs"))).toContain("fn main()");
    expect(new TextDecoder().decode(previewFileBytes("mystery.bin"))).toBe("Preview of mystery.bin\n");
    expect(previewFileBytes("a.ts")).toBeInstanceOf(ArrayBuffer);
  });
});
