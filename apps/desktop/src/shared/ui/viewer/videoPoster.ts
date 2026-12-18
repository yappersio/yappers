// A video's first frame as its poster in the message column, so the tile is a picture before
// anyone presses Play. Only for a video already on this device and inside the inline budget: the
// bytes are read from the local file (never fetched for this), decoded off screen, one frame is
// drawn to a canvas, and the result is a small JPEG Blob. The app permits blob: images only for local previews.

import { memoryScaledBudget } from "../../browser/deviceMemory";
import { previewBlobType } from "../../files/fileKind";
import { isMobileRuntime } from "../../platform/mobileRuntime";
import { BoundedLruCache } from "../../cache/boundedLruCache";
import { INLINE_ATTACHMENT_MAX_BYTES } from "./inlineAttachmentPreview";
import type { ViewerSource } from "./previewContent";

/** Where the poster is taken: past a black first frame, inside any real clip. */
const POSTER_TIME_S = 0.1;
/** The poster's longer edge in pixels: a tile is at most 360 px wide, so this holds a sharp frame. */
const POSTER_EDGE_PX = 480;
const POSTER_TIMEOUT_MS = 8_000;
/** The most local video bytes a 480 px poster reads; larger videos keep the no-poster fallback. */
export const SENDER_POSTER_MAX_SOURCE_BYTES = 16 * 1024 * 1024;

export interface VideoPoster {
  url: string;
  width: number;
  height: number;
  /** Seconds; null when the video does not say. */
  duration: number | null;
}

type LocalPoster = Omit<VideoPoster, "url"> & { blob: Blob };
export const VIDEO_POSTER_CACHE_MAX_ENTRIES = 256;
const POSTER_CACHE_BASE_BYTES = 8 * 1024 * 1024;
const posters = new BoundedLruCache<LocalPoster>({
  maxEntries: VIDEO_POSTER_CACHE_MAX_ENTRIES,
  maxBytes: memoryScaledBudget(isMobileRuntime() ? POSTER_CACHE_BASE_BYTES / 2 : POSTER_CACHE_BASE_BYTES),
  sizeOf: (poster) => poster.blob.size,
});

/** One poster extraction at a time: decoding a frame holds a video decoder and a canvas. */
let posterGate: Promise<void> = Promise.resolve();
function runPosterExclusive<T>(job: () => Promise<T>): Promise<T> {
  const run = posterGate.then(job, job);
  posterGate = run.then(() => undefined, () => undefined);
  return run;
}

/** Cache successful frames only. A failed read can be temporary. */
export function cachedVideoPoster(identity: string): LocalPoster | undefined {
  return posters.get(identity);
}

/** Drops every cached poster (an account change, or a test). */
export function clearVideoPosterCache(): void {
  posters.clear();
}

/** A poster is drawn only for a video that is here already and small enough to play inline. */
export function videoPosterEligible(source: Pick<ViewerSource, "sizeBytes">, available: boolean): boolean {
  return available && source.sizeBytes > 0 && source.sizeBytes <= INLINE_ATTACHMENT_MAX_BYTES
    && source.sizeBytes <= SENDER_POSTER_MAX_SOURCE_BYTES;
}

/** Reads the local file and draws its first frame; null when it cannot be decoded in time. */
export async function takeVideoPoster(identity: string, source: ViewerSource, live: () => boolean): Promise<LocalPoster | null> {
  const known = posters.get(identity);
  if (known !== undefined) return known;
  return runPosterExclusive(async () => {
    if (!live()) return null;
    const cached = posters.get(identity);
    if (cached !== undefined) return cached;
    let objectUrl: string | null = null;
    try {
      const bytes = await source.load();
      if (!live() || bytes.byteLength === 0 || bytes.byteLength > SENDER_POSTER_MAX_SOURCE_BYTES) return null;
      objectUrl = URL.createObjectURL(new Blob([bytes], { type: previewBlobType(source.fileName, source.mediaType, "video") }));
      const poster = await frameOf(objectUrl, live);
      if (poster === null || !live()) return null;
      posters.set(identity, poster);
      return poster;
    } catch {
      return null;
    } finally {
      if (objectUrl !== null) URL.revokeObjectURL(objectUrl);
    }
  });
}

/** The first frame of a video, drawn to a canvas of at most [`POSTER_EDGE_PX`] on its longer edge. */
interface Frame {
  canvas: HTMLCanvasElement;
  width: number;
  height: number;
  /** Seconds; null when the video does not say. */
  duration: number | null;
}

function releaseCanvas(canvas: HTMLCanvasElement): void {
  canvas.width = 0;
  canvas.height = 0;
}

function firstFrame(
  url: string,
  timeoutMs: number,
  preload: "auto" | "metadata",
  live: () => boolean = () => true,
): Promise<Frame | null> {
  return new Promise((resolve) => {
    const video = document.createElement("video");
    video.muted = true;
    video.preload = preload;
    video.playsInline = true;
    let settled = false;
    let timer = 0;
    let poll = 0;
    const finish = (frame: Frame | null) => {
      if (settled) return;
      settled = true;
      window.clearTimeout(timer);
      window.clearInterval(poll);
      video.pause();
      video.removeAttribute("src");
      video.load();
      resolve(frame);
    };
    const cancelled = () => {
      if (live()) return false;
      finish(null);
      return true;
    };
    timer = window.setTimeout(() => finish(null), timeoutMs);
    poll = window.setInterval(cancelled, 50);
    video.addEventListener("error", () => finish(null), { once: true });
    video.addEventListener("loadedmetadata", () => {
      if (cancelled()) return;
      const end = Number.isFinite(video.duration) ? video.duration : POSTER_TIME_S;
      video.currentTime = Math.min(POSTER_TIME_S, Math.max(0, end / 2));
    }, { once: true });
    video.addEventListener("seeked", () => {
      if (cancelled()) return;
      const { videoWidth: width, videoHeight: height } = video;
      if (width === 0 || height === 0) return finish(null);
      const scale = Math.min(1, POSTER_EDGE_PX / Math.max(width, height));
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(width * scale));
      canvas.height = Math.max(1, Math.round(height * scale));
      const context = canvas.getContext("2d");
      if (context === null) {
        releaseCanvas(canvas);
        return finish(null);
      }
      try {
        context.drawImage(video, 0, 0, canvas.width, canvas.height);
      } catch {
        releaseCanvas(canvas);
        return finish(null);
      }
      finish({ canvas, width, height, duration: Number.isFinite(video.duration) && video.duration > 0 ? video.duration : null });
    }, { once: true });
    video.src = url;
    if (cancelled()) return;
  });
}

async function frameOf(url: string, live: () => boolean): Promise<LocalPoster | null> {
  const frame = await firstFrame(url, POSTER_TIMEOUT_MS, "auto", live);
  if (!frame) return null;
  try {
    const blob = await new Promise<Blob | null>((resolve) => frame.canvas.toBlob(resolve, "image/jpeg", 0.8));
    return blob?.size ? { blob, width: frame.width, height: frame.height, duration: frame.duration } : null;
  } finally {
    releaseCanvas(frame.canvas);
  }
}

/** The sender's poster of a video: a JPEG of at most 480 px and 48 KiB (`hub_core::video_poster`). */
export const SENDER_POSTER_MAX_BYTES = 48 * 1024;
/** A sender gives up on a poster after this long and sends the video without one. */
export const SENDER_POSTER_TIMEOUT_MS = 5_000;
/** Encoder qualities tried in turn until the JPEG is small enough. */
const SENDER_POSTER_QUALITIES = [0.8, 0.7, 0.6, 0.5, 0.4, 0.3, 0.2] as const;

/** Encodes `canvas` as the best-quality JPEG of at most `limit` bytes; null when even the lowest is bigger. */
export async function encodePosterJpeg(canvas: HTMLCanvasElement, limit = SENDER_POSTER_MAX_BYTES): Promise<Uint8Array | null> {
  for (const quality of SENDER_POSTER_QUALITIES) {
    const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/jpeg", quality));
    if (blob === null || blob.type !== "image/jpeg") return null;
    if (blob.size > 0 && blob.size <= limit) return new Uint8Array(await blob.arrayBuffer());
  }
  return null;
}

/**
 * Draws the poster from bytes already read, with the caller's lifetime: null when the
 * video cannot be decoded, no quality fits, it takes longer than
 * [`SENDER_POSTER_TIMEOUT_MS`], or `live` stops being true before and after encoding.
 */
async function drawSenderPosterBytes(
  bytes: ArrayBuffer,
  fileName: string,
  mediaType: string,
  live: () => boolean,
): Promise<Uint8Array | null> {
  if (bytes.byteLength === 0 || bytes.byteLength > SENDER_POSTER_MAX_SOURCE_BYTES) return null;
  const url = URL.createObjectURL(new Blob([bytes], { type: previewBlobType(fileName, mediaType, "video") }));
  let frame: Frame | null = null;
  try {
    frame = await firstFrame(url, SENDER_POSTER_TIMEOUT_MS, "metadata", live);
    if (frame === null || !live()) return null;
    const jpeg = await encodePosterJpeg(frame.canvas);
    return live() ? jpeg : null;
  } catch {
    return null;
  } finally {
    if (frame !== null) releaseCanvas(frame.canvas);
    URL.revokeObjectURL(url);
  }
}

/**
 * Draws the poster a sender attaches to a video it sends: its first frame, taken at about 0.1 s
 * from the local bytes, as a JPEG within the poster bounds. Null when the video cannot be
 * decoded, no quality fits, or it takes longer than [`SENDER_POSTER_TIMEOUT_MS`]: the video then
 * goes without a poster.
 */
export function drawSenderPoster(
  bytes: ArrayBuffer,
  fileName: string,
  mediaType: string,
  live: () => boolean = () => true,
): Promise<Uint8Array | null> {
  if (bytes.byteLength === 0 || bytes.byteLength > SENDER_POSTER_MAX_SOURCE_BYTES) return Promise.resolve(null);
  return runPosterExclusive(async () => {
    if (!live()) return null;
    return drawSenderPosterBytes(bytes, fileName, mediaType, live);
  });
}

/**
 * Queues the authorized source read and the poster decode together behind the one extraction
 * gate, so concurrent sends do not each hold a 16 MiB source while waiting to decode. A read
 * refusal (the selection disappeared) propagates to the caller; `live` is rechecked before the
 * read, before decoding and after encoding.
 */
export function drawSenderPosterFromSource(
  read: () => Promise<ArrayBuffer>,
  fileName: string,
  mediaType: string,
  live: () => boolean = () => true,
): Promise<Uint8Array | null> {
  return runPosterExclusive(async () => {
    if (!live()) return null;
    const bytes = await read();
    if (!live()) return null;
    return drawSenderPosterBytes(bytes, fileName, mediaType, live);
  });
}
