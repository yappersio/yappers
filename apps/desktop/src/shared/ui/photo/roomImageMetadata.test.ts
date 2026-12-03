import { describe, expect, it } from "vitest";

import { encodeScopedSpaceAvatar } from "../../../features/scopedSpaces/scopedAvatarActions";
import { encodeCover, type CoverEncoder } from "../../../features/scopedSpaces/coverEncoding";

import { stripRoomImageMetadata } from "./roomImageMetadata";

const ALLOWED = new Set(["IHDR", "PLTE", "IDAT", "IEND", "tRNS", "gAMA", "cHRM", "sRGB", "pHYs"]);

function crc32(bytes: Uint8Array): number {
  let crc = 0xffffffff;
  for (const byte of bytes) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) crc = (crc >>> 1) ^ (0xedb88320 & -(crc & 1));
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function concat(parts: Uint8Array[]): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(parts.reduce((total, part) => total + part.length, 0));
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

function chunk(type: string, data: Uint8Array): Uint8Array {
  const out = new Uint8Array(12 + data.length);
  const view = new DataView(out.buffer);
  view.setUint32(0, data.length);
  for (let index = 0; index < 4; index += 1) out[4 + index] = type.charCodeAt(index);
  out.set(data, 8);
  view.setUint32(8 + data.length, crc32(out.subarray(4, 8 + data.length)));
  return out;
}

async function deflate(bytes: Uint8Array, format: "deflate"): Promise<Uint8Array> {
  const stream = new Blob([bytes.slice().buffer as ArrayBuffer]).stream().pipeThrough(new CompressionStream(format));
  return new Uint8Array(await new Response(stream).arrayBuffer());
}

async function inflate(bytes: Uint8Array): Promise<Uint8Array> {
  const stream = new Blob([bytes.slice().buffer as ArrayBuffer]).stream().pipeThrough(new DecompressionStream("deflate"));
  return new Uint8Array(await new Response(stream).arrayBuffer());
}

const WIDTH = 4;
const HEIGHT = 3;

/** An RGBA PNG as WebKit can write it: an ICC profile, text and a private chunk around the picture. */
async function webkitPng(): Promise<Uint8Array<ArrayBuffer>> {
  const header = new Uint8Array(13);
  const view = new DataView(header.buffer);
  view.setUint32(0, WIDTH);
  view.setUint32(4, HEIGHT);
  header.set([8, 6, 0, 0, 0], 8);
  const raw = new Uint8Array(HEIGHT * (1 + WIDTH * 4)).map((_, index) => index % 251);
  for (let row = 0; row < HEIGHT; row += 1) raw[row * (1 + WIDTH * 4)] = 0;
  const text = (value: string) => new TextEncoder().encode(value);
  return concat([
    Uint8Array.of(0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a),
    chunk("IHDR", header),
    chunk("iCCP", concat([text("Display P3\0\0"), await deflate(text("profile"), "deflate")])),
    chunk("sRGB", Uint8Array.of(0)),
    chunk("tEXt", text("Software\0WebKit")),
    chunk("iTXt", text("XML:com.adobe.xmp\0\0\0\0\0<x/>")),
    chunk("pHYs", Uint8Array.of(0, 0, 0x0b, 0x13, 0, 0, 0x0b, 0x13, 1)),
    chunk("IDAT", await deflate(raw, "deflate")),
    chunk("zzZz", text("private")),
    chunk("IEND", new Uint8Array()),
  ]);
}

interface PngChunk { type: string; data: Uint8Array; crcValid: boolean }

function pngChunks(bytes: Uint8Array): PngChunk[] {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const chunks: PngChunk[] = [];
  let offset = 8;
  while (offset < bytes.length) {
    const length = view.getUint32(offset);
    const type = String.fromCharCode(...bytes.subarray(offset + 4, offset + 8));
    const data = bytes.subarray(offset + 8, offset + 8 + length);
    const crc = view.getUint32(offset + 8 + length);
    chunks.push({ type, data, crcValid: crc === crc32(bytes.subarray(offset + 4, offset + 8 + length)) });
    offset += 12 + length;
  }
  expect(offset).toBe(bytes.length);
  return chunks;
}

function base64Bytes(base64: string): Uint8Array {
  return Uint8Array.from(atob(base64), (character) => character.charCodeAt(0));
}

/** A baseline JPEG's segments as ImageIO writes them: JFIF, Exif, an ICC profile and a comment. */
function segment(marker: number, payload: Uint8Array): Uint8Array {
  return concat([Uint8Array.of(0xff, marker, (payload.length + 2) >> 8, (payload.length + 2) & 0xff), payload]);
}

function webkitJpeg(): Uint8Array<ArrayBuffer> {
  const text = (value: string) => new TextEncoder().encode(value);
  return concat([
    Uint8Array.of(0xff, 0xd8),
    segment(0xe0, concat([text("JFIF\0"), Uint8Array.of(1, 1, 0, 0, 72, 0, 72, 0, 0)])),
    segment(0xe1, concat([text("Exif\0\0"), Uint8Array.of(0x4d, 0x4d, 0, 42)])),
    segment(0xe2, concat([text("ICC_PROFILE\0"), Uint8Array.of(1, 1, 9, 9)])),
    segment(0xdb, new Uint8Array(65)),
    segment(0xc0, Uint8Array.of(8, 0, 1, 0, 1, 1, 1, 0x11, 0)),
    segment(0xfe, text("comment")),
    segment(0xc4, new Uint8Array(20)),
    segment(0xee, concat([text("Adobe"), Uint8Array.of(0, 100, 0, 0, 0, 0, 0)])),
    segment(0xda, Uint8Array.of(1, 1, 0, 0, 0x3f, 0)),
    Uint8Array.of(0x12, 0xff, 0x00, 0x34, 0xff, 0xd9),
  ]);
}

function jpegMarkersBeforeScan(bytes: Uint8Array): number[] {
  const markers: number[] = [];
  let offset = 2;
  while (bytes[offset + 1] !== 0xda) {
    markers.push(bytes[offset + 1]);
    offset += 2 + ((bytes[offset + 2] << 8) | bytes[offset + 3]);
  }
  return markers;
}

describe("stripRoomImageMetadata", () => {
  it("keeps only the allowed PNG chunks, each with a valid CRC, and the picture still decodes", async () => {
    const source = await webkitPng();
    const stripped = stripRoomImageMetadata(source, "image/png");
    const chunks = pngChunks(stripped);
    expect(chunks.map((entry) => entry.type)).toEqual(["IHDR", "sRGB", "pHYs", "IDAT", "IEND"]);
    expect(chunks.every((entry) => ALLOWED.has(entry.type) && entry.crcValid)).toBe(true);
    const original = pngChunks(source).find((entry) => entry.type === "IDAT");
    const idat = chunks.find((entry) => entry.type === "IDAT");
    expect(idat?.data).toEqual(original?.data);
    const pixels = await inflate(idat?.data ?? new Uint8Array());
    expect(pixels.length).toBe(HEIGHT * (1 + WIDTH * 4));
  });

  it("returns a PNG that has nothing to drop unchanged", async () => {
    const clean = stripRoomImageMetadata(await webkitPng(), "image/png");
    expect(stripRoomImageMetadata(clean, "image/png")).toBe(clean);
  });

  it("keeps a canvas JPEG's JFIF, Adobe, tables, frame and scan, and drops Exif, ICC and comments", () => {
    const source = webkitJpeg();
    const stripped = stripRoomImageMetadata(source, "image/jpeg");
    expect(jpegMarkersBeforeScan(stripped)).toEqual([0xe0, 0xdb, 0xc0, 0xc4, 0xee]);
    const scan = source.subarray(source.length - 14);
    expect(stripped.subarray(stripped.length - 14)).toEqual(scan);
    expect(Array.from(stripped.subarray(0, 2))).toEqual([0xff, 0xd8]);
  });

  it("returns a JPEG as Chrome writes it (JFIF only) unchanged", () => {
    const clean = stripRoomImageMetadata(webkitJpeg(), "image/jpeg");
    expect(stripRoomImageMetadata(clean, "image/jpeg")).toBe(clean);
  });

  it("returns bytes it cannot walk unchanged", () => {
    const truncated = Uint8Array.of(0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 9, 0x69);
    expect(stripRoomImageMetadata(truncated, "image/png")).toBe(truncated);
    const webp = Uint8Array.of(1, 2, 3);
    expect(stripRoomImageMetadata(webp, "image/webp")).toBe(webp);
  });
});

describe("room image uploads drop what the backend refuses", () => {
  it("a Space icon or group photo PNG keeps only allowed chunks", async () => {
    const encoded = encodeScopedSpaceAvatar(await webkitPng(), "image/png");
    if (encoded.kind !== "valid") throw new Error("expected a valid encoding");
    expect(pngChunks(base64Bytes(encoded.avatarBase64)).every((entry) => ALLOWED.has(entry.type))).toBe(true);
  });

  it("a Space icon JPEG drops its Exif and ICC segments", () => {
    const encoded = encodeScopedSpaceAvatar(webkitJpeg(), "image/jpeg");
    if (encoded.kind !== "valid") throw new Error("expected a valid encoding");
    expect(jpegMarkersBeforeScan(base64Bytes(encoded.avatarBase64))).toEqual([0xe0, 0xdb, 0xc0, 0xc4, 0xee]);
  });

  it("a cover JPEG drops its Exif and ICC segments", async () => {
    const encoder: CoverEncoder = {
      encode: () => Promise.resolve(new Blob([webkitJpeg()], { type: "image/jpeg" })),
    };
    const result = await encodeCover(encoder, 1600);
    if (result.kind !== "encoded") throw new Error("expected an encoded cover");
    expect(jpegMarkersBeforeScan(result.bytes)).toEqual([0xe0, 0xdb, 0xc0, 0xc4, 0xee]);
  });
});
