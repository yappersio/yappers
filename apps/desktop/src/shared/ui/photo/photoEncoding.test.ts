import { describe, expect, it } from "vitest";

import {
  encodePhoto,
  outputSides,
  type PhotoEncoder,
  type PhotoMediaType,
  type PhotoSpec,
} from "./photoEncoding";

const SPEC: PhotoSpec = {
  formats: ["image/webp", "image/jpeg"],
  maxBytes: 1000,
  sides: [384, 256, 128],
  qualities: [0.9, 0.7, 0.5],
};

interface Attempt {
  side: number;
  type: PhotoMediaType;
  quality: number;
}

/**
 * An encoder whose file size is `size(attempt)`; a type in `unsupported` is answered as a PNG, the
 * way a webview without that encoder does, and `null` stands for no canvas at all.
 */
function fakeEncoder(
  size: (attempt: Attempt) => number,
  unsupported: readonly PhotoMediaType[] = [],
): PhotoEncoder & { attempts: Attempt[] } {
  const attempts: Attempt[] = [];
  return {
    attempts,
    async encode(side, type, quality) {
      attempts.push({ side, type, quality });
      const answered = unsupported.includes(type) ? "image/png" : type;
      return new Blob([new Uint8Array(size({ side, type, quality }))], { type: answered });
    },
  };
}

describe("outputSides", () => {
  it("keeps the spec's sides for a large crop", () => {
    expect(outputSides(SPEC, 2000)).toEqual([384, 256, 128]);
  });

  it("never enlarges a small crop: the first side is the crop's own", () => {
    expect(outputSides(SPEC, 300)).toEqual([300, 256, 128]);
    expect(outputSides(SPEC, 100)).toEqual([100]);
    expect(outputSides(SPEC, 0.4)).toEqual([1]);
  });
});

describe("encodePhoto", () => {
  it("takes the first attempt that fits: the best format, side and quality", async () => {
    const encoder = fakeEncoder(() => 400);
    const result = await encodePhoto(encoder, SPEC, 2000);
    expect(result.kind).toBe("encoded");
    if (result.kind !== "encoded") return;
    expect(result.photo).toMatchObject({ mediaType: "image/webp", side: 384 });
    expect(result.photo.bytes.byteLength).toBe(400);
    expect(encoder.attempts).toEqual([{ side: 384, type: "image/webp", quality: 0.9 }]);
  });

  it("steps the quality down, then the size, until the file fits", async () => {
    // Over the limit above 256 px, or at any 256 px quality above 0.5.
    const encoder = fakeEncoder(({ side, quality }) => (side > 256 ? 5000 : quality > 0.5 ? 2000 : 900));
    const result = await encodePhoto(encoder, SPEC, 2000);
    expect(result.kind).toBe("encoded");
    if (result.kind !== "encoded") return;
    expect(result.photo).toMatchObject({ mediaType: "image/webp", side: 256 });
    expect(encoder.attempts.map((attempt) => [attempt.side, attempt.quality])).toEqual([
      [384, 0.9],
      [384, 0.7],
      [384, 0.5],
      [256, 0.9],
      [256, 0.7],
      [256, 0.5],
    ]);
  });

  it("falls back to JPEG when the webview cannot encode WebP (WKWebView)", async () => {
    const encoder = fakeEncoder(() => 400, ["image/webp"]);
    const result = await encodePhoto(encoder, SPEC, 2000);
    expect(result.kind).toBe("encoded");
    if (result.kind !== "encoded") return;
    expect(result.photo.mediaType).toBe("image/jpeg");
    // WebP was asked once, seen unsupported, and not tried at another side or quality.
    expect(encoder.attempts.filter((attempt) => attempt.type === "image/webp")).toHaveLength(1);
  });

  it("falls back to JPEG when WebP never fits, and to a smaller side as well", async () => {
    const encoder = fakeEncoder(({ type, side }) => (type === "image/webp" ? 9000 : side > 128 ? 3000 : 800));
    const result = await encodePhoto(encoder, SPEC, 2000);
    expect(result.kind).toBe("encoded");
    if (result.kind !== "encoded") return;
    expect(result.photo).toMatchObject({ mediaType: "image/jpeg", side: 128 });
  });

  it("tries a lossless format once per side, whatever the qualities", async () => {
    const encoder = fakeEncoder(({ side }) => (side > 256 ? 2000 : 500));
    const result = await encodePhoto(encoder, { ...SPEC, formats: ["image/png", "image/jpeg"] }, 2000);
    expect(result.kind).toBe("encoded");
    if (result.kind !== "encoded") return;
    expect(result.photo).toMatchObject({ mediaType: "image/png", side: 256 });
    expect(encoder.attempts).toEqual([
      { side: 384, type: "image/png", quality: 1 },
      { side: 256, type: "image/png", quality: 1 },
    ]);
  });

  it("fails as too large when nothing fits, and as unsupported when nothing encodes", async () => {
    const huge = await encodePhoto(fakeEncoder(() => 99_999), SPEC, 2000);
    expect(huge).toEqual({ kind: "failed", reason: "too_large" });
    const none = await encodePhoto(fakeEncoder(() => 10, ["image/webp", "image/jpeg"]), SPEC, 2000);
    expect(none).toEqual({ kind: "failed", reason: "unsupported" });
    const nothing: PhotoEncoder = { encode: async () => null };
    expect(await encodePhoto(nothing, SPEC, 2000)).toEqual({ kind: "failed", reason: "unsupported" });
  });

  it("reads an empty file as a failed attempt, not a fit", async () => {
    const encoder = fakeEncoder(({ side }) => (side === 384 ? 0 : 700));
    const result = await encodePhoto(encoder, SPEC, 2000);
    expect(result.kind).toBe("encoded");
    if (result.kind !== "encoded") return;
    expect(result.photo.side).toBe(256);
  });

  it("stops between attempts when the caller cancels", async () => {
    const controller = new AbortController();
    const encoder = fakeEncoder(() => 99_999);
    const inner = encoder.encode.bind(encoder);
    encoder.encode = async (side, type, quality) => {
      const blob = await inner(side, type, quality);
      controller.abort();
      return blob;
    };
    const result = await encodePhoto(encoder, SPEC, 2000, controller.signal);
    expect(result).toEqual({ kind: "failed", reason: "aborted" });
    expect(encoder.attempts).toHaveLength(1);
  });
});
