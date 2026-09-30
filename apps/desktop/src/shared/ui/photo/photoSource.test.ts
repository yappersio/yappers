import { describe, expect, it, vi } from "vitest";

import {
  SOURCE_MAX_BYTES,
  WORKING_MAX_SIDE,
  readPhoto,
  readPhotoSize,
  sniffPhotoKind,
  type PhotoDecoder,
} from "./photoSource";

type Bytes = Uint8Array<ArrayBuffer>;

function bytes(...parts: (number[] | string)[]): Bytes {
  const out: number[] = [];
  for (const part of parts) {
    if (typeof part === "string") out.push(...Array.from(part, (character) => character.charCodeAt(0)));
    else out.push(...part);
  }
  return new Uint8Array(out);
}

const be32 = (value: number) => [value >>> 24, (value >>> 16) & 255, (value >>> 8) & 255, value & 255];
const le32 = (value: number) => [value & 255, (value >>> 8) & 255, (value >>> 16) & 255, value >>> 24];
const le16 = (value: number) => [value & 255, value >>> 8];
const be16 = (value: number) => [value >>> 8, value & 255];

function png(width: number, height: number): Bytes {
  return bytes([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], be32(13), "IHDR", be32(width), be32(height), [8, 6, 0, 0, 0]);
}

function jpeg(width: number, height: number): Bytes {
  const app0 = [0xff, 0xe0, 0x00, 0x10, ...Array.from("JFIF\0", (c) => c.charCodeAt(0)), 1, 1, 0, 0, 1, 0, 1, 0, 0];
  const frame = [0xff, 0xc0, 0x00, 0x0b, 8, ...be16(height), ...be16(width), 1, 1, 0x11, 0];
  return bytes([0xff, 0xd8], app0, frame);
}

function gif(width: number, height: number): Bytes {
  return bytes("GIF89a", le16(width), le16(height), [0, 0, 0]);
}

function webpLossy(width: number, height: number): Bytes {
  return bytes("RIFF", le32(30), "WEBP", "VP8 ", le32(10), [0, 0, 0, 0x9d, 0x01, 0x2a], le16(width), le16(height));
}

function webpLossless(width: number, height: number): Bytes {
  const bits = (width - 1) | ((height - 1) << 14);
  return bytes("RIFF", le32(25), "WEBP", "VP8L", le32(5), [0x2f], le32(bits), [0, 0, 0, 0, 0]);
}

function webpExtended(width: number, height: number): Bytes {
  const u24 = (value: number) => [value & 255, (value >>> 8) & 255, value >>> 16];
  return bytes("RIFF", le32(30), "WEBP", "VP8X", le32(10), [0, 0, 0, 0], u24(width - 1), u24(height - 1), [0, 0, 0, 0]);
}

function bmp(width: number, height: number): Bytes {
  return bytes("BM", le32(0), le32(0), le32(54), le32(40), le32(width), le32(height));
}

describe("sniffing a picked file", () => {
  it("names the five kinds by their signatures", () => {
    expect(sniffPhotoKind(png(1, 1))).toBe("png");
    expect(sniffPhotoKind(jpeg(1, 1))).toBe("jpeg");
    expect(sniffPhotoKind(gif(1, 1))).toBe("gif");
    expect(sniffPhotoKind(webpLossy(1, 1))).toBe("webp");
    expect(sniffPhotoKind(bmp(1, 1))).toBe("bmp");
  });

  it("refuses everything else, text and SVG included", () => {
    expect(sniffPhotoKind(bytes("<svg xmlns='http://www.w3.org/2000/svg'/>"))).toBeNull();
    expect(sniffPhotoKind(bytes("hello"))).toBeNull();
    expect(sniffPhotoKind(bytes("RIFF", le32(4), "WAVE"))).toBeNull();
    expect(sniffPhotoKind(new Uint8Array())).toBeNull();
  });
});

describe("reading a picture's stated size", () => {
  it("reads it from each kind's header", () => {
    expect(readPhotoSize(png(640, 480), "png")).toEqual({ width: 640, height: 480 });
    expect(readPhotoSize(jpeg(4000, 3000), "jpeg")).toEqual({ width: 4000, height: 3000 });
    expect(readPhotoSize(gif(120, 90), "gif")).toEqual({ width: 120, height: 90 });
    expect(readPhotoSize(webpLossy(512, 384), "webp")).toEqual({ width: 512, height: 384 });
    expect(readPhotoSize(webpLossless(300, 200), "webp")).toEqual({ width: 300, height: 200 });
    expect(readPhotoSize(webpExtended(1920, 1080), "webp")).toEqual({ width: 1920, height: 1080 });
    expect(readPhotoSize(bmp(200, 100), "bmp")).toEqual({ width: 200, height: 100 });
  });

  it("reads a top-down bitmap's negative height as its size", () => {
    const topDown = bytes("BM", le32(0), le32(0), le32(54), le32(40), le32(200), le32(0x100000000 - 100));
    expect(readPhotoSize(topDown, "bmp")).toEqual({ width: 200, height: 100 });
  });

  it("skips a JPEG's leading segments to find the frame header", () => {
    const exif = [0xff, 0xe1, 0x00, 0x08, 0, 0, 0, 0, 0, 0];
    const frame = jpeg(70, 50).subarray(2 + 18);
    expect(readPhotoSize(bytes([0xff, 0xd8], exif, Array.from(frame)), "jpeg")).toEqual({ width: 70, height: 50 });
  });

  it("answers null for a header that is none: a signature followed by junk, or an odd bitmap header", () => {
    const junk = bytes([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], "this is not really a png at all");
    expect(sniffPhotoKind(junk)).toBe("png");
    expect(readPhotoSize(junk, "png")).toBeNull();
    const oddBitmap = bytes("BM", le32(0), le32(0), le32(54), le32(7), le32(200), le32(100));
    expect(readPhotoSize(oddBitmap, "bmp")).toBeNull();
  });

  it("answers null for a truncated header and for a zero size", () => {
    expect(readPhotoSize(png(640, 480).subarray(0, 20), "png")).toBeNull();
    expect(readPhotoSize(jpeg(10, 10).subarray(0, 12), "jpeg")).toBeNull();
    expect(readPhotoSize(png(0, 480), "png")).toBeNull();
    expect(readPhotoSize(bytes([0xff, 0xd8, 0x00, 0x00, 0x00, 0x00]), "jpeg")).toBeNull();
  });
});

function fakeBitmap(width: number, height: number) {
  return { width, height, close: vi.fn() } as unknown as ImageBitmap;
}

/** A file of `head` followed by `filler` zero bytes. */
function file(head: Bytes, filler = 100): Blob {
  return new Blob([head, new Uint8Array(filler)]);
}

describe("readPhoto", () => {
  it("decodes a fair picture as it is", async () => {
    const decode = vi.fn<PhotoDecoder>(async () => fakeBitmap(640, 480));
    const result = await readPhoto(file(png(640, 480)), decode);
    expect(result.kind).toBe("read");
    if (result.kind !== "read") return;
    expect(result.source.kind).toBe("png");
    expect(result.source.size).toEqual({ width: 640, height: 480 });
    expect(decode).toHaveBeenCalledTimes(1);
    expect(decode).toHaveBeenCalledWith(expect.anything());
  });

  it("refuses an empty file, a huge file and a file that is no picture, decoding nothing", async () => {
    const decode = vi.fn<PhotoDecoder>();
    expect(await readPhoto(new Blob([]), decode)).toEqual({ kind: "failed", error: "empty" });
    const large = { size: SOURCE_MAX_BYTES + 1 } as unknown as Blob;
    expect(await readPhoto(large, decode)).toEqual({ kind: "failed", error: "file_too_big" });
    expect(await readPhoto(new Blob(["just some text"]), decode)).toEqual({ kind: "failed", error: "not_an_image" });
    expect(await readPhoto(new Blob(["<svg></svg>"]), decode)).toEqual({ kind: "failed", error: "not_an_image" });
    expect(decode).not.toHaveBeenCalled();
  });

  it("refuses a picture whose header states too many pixels, before decoding it", async () => {
    const decode = vi.fn<PhotoDecoder>();
    const result = await readPhoto(file(jpeg(20_000, 10_000)), decode);
    expect(result).toEqual({ kind: "failed", error: "too_many_pixels" });
    expect(decode).not.toHaveBeenCalled();
  });

  it("reads a picture with a signature and no real header as unreadable, not as too large", async () => {
    const junk = bytes([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], "this is not really a png at all");
    const decode = vi.fn<PhotoDecoder>(async () => {
      throw new DOMException("The source image could not be decoded.", "InvalidStateError");
    });
    expect(await readPhoto(new Blob([junk]), decode)).toEqual({ kind: "failed", error: "unreadable" });
  });

  it("reports a corrupt picture the webview cannot decode as unreadable", async () => {
    const decode = vi.fn<PhotoDecoder>(async () => {
      throw new DOMException("The source image could not be decoded.", "InvalidStateError");
    });
    expect(await readPhoto(file(png(640, 480)), decode)).toEqual({ kind: "failed", error: "unreadable" });
  });

  it("refuses a picture too small to crop, and frees its bitmap", async () => {
    const bitmap = fakeBitmap(20, 400);
    const result = await readPhoto(file(png(20, 400)), async () => bitmap);
    expect(result).toEqual({ kind: "failed", error: "too_small" });
    expect(bitmap.close).toHaveBeenCalled();
  });

  it("scales a large picture's working copy down to the working size", async () => {
    const full = fakeBitmap(6000, 4000);
    const scaled = fakeBitmap(WORKING_MAX_SIDE, 1707);
    const decode = vi.fn<PhotoDecoder>(async (_image, options) => (options === undefined ? full : scaled));
    const result = await readPhoto(file(jpeg(6000, 4000)), decode);
    expect(result.kind).toBe("read");
    if (result.kind !== "read") return;
    expect(result.source.size).toEqual({ width: WORKING_MAX_SIDE, height: 1707 });
    expect(decode).toHaveBeenLastCalledWith(full, { resizeWidth: WORKING_MAX_SIDE, resizeQuality: "high" });
    expect(full.close).toHaveBeenCalled();
  });

  it("decodes a huge picture scaled down from the start, along its longer side", async () => {
    const decode = vi.fn<PhotoDecoder>(async () => fakeBitmap(1920, 2560));
    const result = await readPhoto(file(jpeg(7500, 10_000)), decode);
    expect(result.kind).toBe("read");
    expect(decode).toHaveBeenCalledTimes(1);
    expect(decode).toHaveBeenCalledWith(expect.anything(), { resizeHeight: WORKING_MAX_SIDE, resizeQuality: "high" });
  });

  it("keeps the full copy when the engine cannot scale it", async () => {
    const full = fakeBitmap(6000, 4000);
    const decode = vi.fn<PhotoDecoder>(async (_image, options) => {
      if (options !== undefined) throw new TypeError("no resize");
      return full;
    });
    const result = await readPhoto(file(jpeg(6000, 4000)), decode);
    expect(result.kind).toBe("read");
    if (result.kind === "read") expect(result.source.bitmap).toBe(full);
  });
});
