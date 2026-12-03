import { describe, expect, it } from "vitest";

import { edgeCanvasJpeg, edgeCanvasJpegStripped, jpegMarkers, jpegPassesAllowList } from "../../../test/roomImageFixtures";

import { PNG_ALLOWED_CHUNKS, stripImageMetadata } from "./imageMetadata";
import { encodePhoto, type PhotoEncoder } from "./photoEncoding";

function chunk(type: string, data: number[]): number[] {
  const length = data.length;
  return [length >>> 24, (length >>> 16) & 255, (length >>> 8) & 255, length & 255, ...[...type].map((c) => c.charCodeAt(0)), ...data, 0, 0, 0, 0];
}

const PNG_HEAD = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

function pngTypes(bytes: Uint8Array): string[] {
  const types: string[] = [];
  for (let at = 8; at + 12 <= bytes.length;) {
    const length = ((bytes[at]! << 24) | (bytes[at + 1]! << 16) | (bytes[at + 2]! << 8) | bytes[at + 3]!) >>> 0;
    types.push(String.fromCharCode(...bytes.subarray(at + 4, at + 8)));
    at += 12 + length;
  }
  return types;
}

describe("stripImageMetadata", () => {
  it("drops the ICC profile the webview's canvas writes into a JPEG and keeps the image", () => {
    const raw = edgeCanvasJpeg("a");
    expect(jpegMarkers(raw)).toContain(0xe2);
    expect(jpegPassesAllowList(raw)).toBe(false);
    const stripped = stripImageMetadata(raw, "image/jpeg");
    expect(jpegMarkers(stripped)).not.toContain(0xe2);
    expect(jpegMarkers(stripped)[0]).toBe(0xe0);
    expect(jpegPassesAllowList(stripped)).toBe(true);
    // The scan and the end of image are untouched.
    expect(stripped.subarray(stripped.length - 2)).toEqual(new Uint8Array([0xff, 0xd9]));
    expect(stripped.length).toBeLessThan(raw.length);
    // The same bytes the Rust tests (`hub-app` space avatar, `hub-net` room branding) send.
    expect(stripped).toEqual(edgeCanvasJpegStripped("a"));
    expect(stripImageMetadata(edgeCanvasJpeg("b"), "image/jpeg")).toEqual(edgeCanvasJpegStripped("b"));
  });

  it("drops EXIF, comments and an Adobe-less APP14 but keeps the frame and tables", () => {
    const raw = edgeCanvasJpeg("b");
    const exif = [0xff, 0xe1, 0x00, 0x08, ...[..."Exif"].map((c) => c.charCodeAt(0)), 0, 0];
    const comment = [0xff, 0xfe, 0x00, 0x05, 0x68, 0x69, 0x21];
    const tagged = new Uint8Array([...raw.subarray(0, 2), ...exif, ...comment, ...raw.subarray(2)]);
    const stripped = stripImageMetadata(tagged, "image/jpeg");
    expect(jpegMarkers(stripped).filter((m) => m === 0xe1 || m === 0xfe || m === 0xe2)).toEqual([]);
    expect(jpegPassesAllowList(stripped)).toBe(true);
  });

  it("keeps only the allow-listed PNG chunks and never a critical one", () => {
    const png = new Uint8Array([
      ...PNG_HEAD,
      ...chunk("IHDR", new Array(13).fill(1)),
      ...chunk("iCCP", [1, 2, 3]),
      ...chunk("tEXt", [4]),
      ...chunk("sRGB", [0]),
      ...chunk("IDAT", [5, 6]),
      ...chunk("IEND", []),
    ]);
    const stripped = stripImageMetadata(png, "image/png");
    expect(pngTypes(stripped)).toEqual(["IHDR", "sRGB", "IDAT", "IEND"]);
    expect(pngTypes(stripped).every((type) => PNG_ALLOWED_CHUNKS.includes(type))).toBe(true);
  });

  it("returns bytes it cannot parse unchanged", () => {
    const junk = new Uint8Array([1, 2, 3, 4]);
    expect(stripImageMetadata(junk, "image/jpeg")).toBe(junk);
    expect(stripImageMetadata(junk, "image/png")).toBe(junk);
    const truncated = edgeCanvasJpeg("a").subarray(0, 30);
    expect(stripImageMetadata(new Uint8Array(truncated), "image/jpeg")).toEqual(truncated);
  });
});

describe("encodePhoto with the webview's own JPEG", () => {
  it("answers the stripped bytes, sized after the strip", async () => {
    const raw = edgeCanvasJpeg("a");
    const encoder: PhotoEncoder = {
      encode: async (_side, type) => new Blob([raw], { type }),
    };
    const result = await encodePhoto(encoder, { formats: ["image/jpeg"], maxBytes: raw.length - 1, sides: [32], qualities: [0.9] }, 32);
    expect(result.kind).toBe("encoded");
    if (result.kind !== "encoded") return;
    expect(jpegPassesAllowList(result.photo.bytes)).toBe(true);
    expect(result.photo.bytes.length).toBeLessThan(raw.length);
  });
});
