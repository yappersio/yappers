// Compresses a cropped photo under a byte limit (test round 1, T9). A spec names the formats to
// try, best first, the output sides from the largest down and the qualities from the best down.
// The first (format, side, quality) whose file fits wins, so a plain photo comes out at once and
// a noisy one steps down until it fits. A webview that cannot encode a format -- macOS's WKWebView
// has no WebP encoder and answers a PNG for one -- is skipped, not failed. Pure of the canvas: an
// encoder object does the drawing, so the ladder is tested with a fake one.

import { stripImageMetadata } from "./imageMetadata";

export type PhotoMediaType = "image/webp" | "image/jpeg" | "image/png";

export interface PhotoSpec {
  /** The formats to try, best first. */
  formats: readonly PhotoMediaType[];
  /** The most bytes the file may have. */
  maxBytes: number;
  /** The output sides in pixels, largest first; a photo smaller than the first is never enlarged. */
  sides: readonly number[];
  /** The lossy qualities to try at each side, best first. */
  qualities: readonly number[];
}

/** Draws the crop and encodes it; the canvas implementation is `canvasPhotoEncoder`. */
export interface PhotoEncoder {
  /**
   * The crop drawn `side` pixels square and encoded as `type` at `quality`; `null` when the
   * webview cannot encode it. A PNG ignores the quality.
   */
  encode(side: number, type: PhotoMediaType, quality: number): Promise<Blob | null>;
}

export interface EncodedPhoto {
  bytes: Uint8Array<ArrayBuffer>;
  mediaType: PhotoMediaType;
  /** The side in pixels: the photo is square. */
  side: number;
}

export type PhotoEncodeFailure =
  /** No format could be encoded by this webview. */
  | "unsupported"
  /** Every side and quality came out over the limit. */
  | "too_large"
  /** The caller cancelled. */
  | "aborted";

export type PhotoEncodeResult =
  | { kind: "encoded"; photo: EncodedPhoto }
  | { kind: "failed"; reason: PhotoEncodeFailure };

/**
 * The output sides to try for a crop of `cropSide` source pixels, largest first: the spec's own
 * sides, but the first is capped at the crop's size, so a small picture is never enlarged.
 */
export function outputSides(spec: PhotoSpec, cropSide: number): number[] {
  const source = Math.max(1, Math.floor(cropSide));
  const largest = Math.min(spec.sides[0] ?? source, source);
  return [largest, ...spec.sides.filter((side) => side < largest)];
}

/**
 * Encodes with the first (format, side, quality) that fits `spec.maxBytes`. The crop's own size
 * caps the sides (`outputSides`); `signal` ends the ladder between two attempts.
 */
export async function encodePhoto(
  encoder: PhotoEncoder,
  spec: PhotoSpec,
  cropSide: number,
  signal?: AbortSignal,
): Promise<PhotoEncodeResult> {
  const sides = outputSides(spec, cropSide);
  let encodable = false;
  for (const type of spec.formats) {
    // A lossless format has one attempt per side.
    const qualities = type === "image/png" ? [1] : spec.qualities;
    let supported = true;
    for (const side of sides) {
      for (const quality of qualities) {
        if (signal?.aborted === true) return { kind: "failed", reason: "aborted" };
        const blob = await encoder.encode(side, type, quality);
        if (blob === null || blob.type !== type) {
          supported = false;
          break;
        }
        encodable = true;
        if (blob.size === 0) continue;
        // The webview's encoder adds parts the backend refuses (an ICC profile in every JPEG):
        // only what the crop drew is kept, and that is what is sized and sent.
        const bytes = stripImageMetadata(new Uint8Array(await blob.arrayBuffer()), type);
        if (bytes.length > 0 && bytes.length <= spec.maxBytes) {
          return { kind: "encoded", photo: { bytes, mediaType: type, side } };
        }
      }
      if (!supported) break;
    }
  }
  return { kind: "failed", reason: encodable ? "too_large" : "unsupported" };
}
