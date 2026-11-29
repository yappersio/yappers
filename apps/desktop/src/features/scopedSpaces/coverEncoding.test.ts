import { describe, expect, it } from "vitest";

import {
  COVER_MAX_BYTES,
  COVER_QUALITY_STEPS,
  coverBase64,
  coverCrop,
  coverHeight,
  coverWidths,
  encodeCover,
  focalInCrop,
  type CoverEncoder,
} from "./coverEncoding";

describe("coverCrop", () => {
  it("takes the full height of a picture wider than 4:1 and centres on the focal x", () => {
    expect(coverCrop({ width: 4000, height: 500 }, { x: 50, y: 50 })).toEqual({ x: 1000, y: 0, width: 2000, height: 500 });
    expect(coverCrop({ width: 4000, height: 500 }, { x: 25, y: 90 })).toEqual({ x: 0, y: 0, width: 2000, height: 500 });
  });

  it("takes the full width of any other picture and centres on the focal y", () => {
    expect(coverCrop({ width: 2000, height: 2000 }, { x: 10, y: 50 })).toEqual({ x: 0, y: 750, width: 2000, height: 500 });
    expect(coverCrop({ width: 2000, height: 2000 }, { x: 10, y: 0 })).toEqual({ x: 0, y: 0, width: 2000, height: 500 });
  });

  it("keeps the window inside the picture at either edge", () => {
    const wide = { width: 4000, height: 500 };
    expect(coverCrop(wide, { x: 100, y: 50 }).x).toBe(2000);
    expect(coverCrop(wide, { x: 0, y: 50 }).x).toBe(0);
    const tall = { width: 800, height: 3000 };
    expect(coverCrop(tall, { x: 50, y: 100 })).toEqual({ x: 0, y: 2800, width: 800, height: 200 });
  });

  it("is always a 4:1 window", () => {
    for (const size of [{ width: 1000, height: 1000 }, { width: 6400, height: 480 }, { width: 333, height: 777 }]) {
      const crop = coverCrop(size, { x: 40, y: 60 });
      expect(crop.width / crop.height).toBeCloseTo(4, 10);
    }
  });
});

describe("focalInCrop", () => {
  it("is the centre of the crop where the crop is centred on the point", () => {
    const size = { width: 4000, height: 500 };
    const crop = coverCrop(size, { x: 50, y: 50 });
    expect(focalInCrop(size, crop, { x: 50, y: 50 })).toEqual({ x: 50, y: 50 });
  });

  it("keeps the whole axis's point where the crop spans the picture", () => {
    const size = { width: 4000, height: 500 };
    const focal = { x: 50, y: 80 };
    expect(focalInCrop(size, coverCrop(size, focal), focal)).toEqual({ x: 50, y: 80 });
  });

  it("puts a point near an edge off-centre in the clamped crop", () => {
    const size = { width: 4000, height: 500 };
    const focal = { x: 5, y: 50 };
    expect(focalInCrop(size, coverCrop(size, focal), focal)).toEqual({ x: 10, y: 50 });
  });
});

describe("output size", () => {
  it("scales down to 1600 wide, then 1200 and 800, never enlarging", () => {
    expect(coverWidths(4000)).toEqual([1600, 1200, 800]);
    expect(coverWidths(1000)).toEqual([1000, 800]);
    expect(coverWidths(500)).toEqual([500]);
    expect(coverWidths(1600)).toEqual([1600, 1200, 800]);
  });

  it("is a quarter as tall as wide", () => {
    expect(coverHeight(1600)).toBe(400);
    expect(coverHeight(1200)).toBe(300);
    expect(coverHeight(3)).toBe(1);
  });
});

/** An encoder whose file size depends on the width and quality it is asked for. */
function fakeEncoder(size: (width: number, quality: number) => number, type = "image/jpeg") {
  const calls: Array<{ width: number; height: number; quality: number }> = [];
  const encoder: CoverEncoder = {
    async encode(width, height, quality) {
      calls.push({ width, height, quality });
      return new Blob([new Uint8Array(size(width, quality))], { type });
    },
  };
  return { encoder, calls };
}

describe("encodeCover", () => {
  it("takes the best quality at the widest size when it fits", async () => {
    const { encoder, calls } = fakeEncoder(() => 1000);
    const result = await encodeCover(encoder, 4000);
    expect(result).toMatchObject({ kind: "encoded", width: 1600, height: 400 });
    expect(calls).toEqual([{ width: 1600, height: 400, quality: COVER_QUALITY_STEPS[0] }]);
  });

  it("lowers the quality stepwise until the file fits the 400 KB limit", async () => {
    const { encoder, calls } = fakeEncoder((_width, quality) => (quality > 0.6 ? COVER_MAX_BYTES + 1 : COVER_MAX_BYTES));
    const result = await encodeCover(encoder, 4000);
    expect(result).toMatchObject({ kind: "encoded", width: 1600 });
    expect(calls.map((call) => call.quality)).toEqual([0.9, 0.82, 0.74, 0.66, 0.58]);
  });

  it("steps down to a narrower picture once the lowest quality is still too large", async () => {
    const { encoder, calls } = fakeEncoder((width) => (width > 1200 ? COVER_MAX_BYTES + 1 : 1000));
    const result = await encodeCover(encoder, 4000);
    expect(result).toMatchObject({ kind: "encoded", width: 1200, height: 300 });
    expect(calls.filter((call) => call.width === 1600)).toHaveLength(COVER_QUALITY_STEPS.length);
  });

  it("refuses when no width and quality fits", async () => {
    const { encoder } = fakeEncoder(() => COVER_MAX_BYTES + 1);
    await expect(encodeCover(encoder, 4000)).resolves.toEqual({ kind: "failed", reason: "too_large" });
  });

  it("calls a webview that cannot answer a JPEG unsupported, not too large", async () => {
    const { encoder } = fakeEncoder(() => 10, "image/png");
    await expect(encodeCover(encoder, 4000)).resolves.toEqual({ kind: "failed", reason: "unsupported" });
    await expect(encodeCover({ encode: async () => null }, 4000)).resolves.toEqual({ kind: "failed", reason: "unsupported" });
  });

  it("stops between two attempts once aborted", async () => {
    const controller = new AbortController();
    controller.abort();
    const { encoder, calls } = fakeEncoder(() => 1000);
    await expect(encodeCover(encoder, 4000, controller.signal)).resolves.toEqual({ kind: "failed", reason: "aborted" });
    expect(calls).toEqual([]);
  });

  it("never offers a file over the limit", async () => {
    const { encoder } = fakeEncoder(() => COVER_MAX_BYTES);
    const result = await encodeCover(encoder, 4000);
    expect(result.kind === "encoded" && result.bytes.byteLength <= COVER_MAX_BYTES).toBe(true);
  });
});

describe("coverBase64", () => {
  it("encodes bytes, including ones past a single chunk", () => {
    expect(coverBase64(new TextEncoder().encode("hello"))).toBe("aGVsbG8=");
    const big = new Uint8Array(100_000).fill(65);
    expect(atob(coverBase64(big))).toBe("A".repeat(100_000));
  });
});
