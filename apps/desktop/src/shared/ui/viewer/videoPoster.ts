// A video's first frame as its poster in the message column, so the tile is a picture before
// anyone presses Play. Only for a video already on this device and inside the inline budget: the
// bytes are read from the local file (never fetched for this), decoded off screen, one frame is
// drawn to a canvas, and the result is a small JPEG data URL kept per attachment.

import { previewBlobType } from "../../files/fileKind";
import { INLINE_ATTACHMENT_MAX_BYTES } from "./inlineAttachmentPreview";
import type { ViewerSource } from "./previewContent";

/** Where the poster is taken: past a black first frame, inside any real clip. */
const POSTER_TIME_S = 0.1;
/** The poster's longer edge in pixels: a tile is at most 360 px wide, so this holds a sharp frame. */
const POSTER_EDGE_PX = 480;
const POSTER_TIMEOUT_MS = 8_000;

export interface VideoPoster {
  url: string;
  width: number;
  height: number;
  /** Seconds; null when the video does not say. */
  duration: number | null;
}

const posters = new Map<string, VideoPoster | null>();

/** The poster already taken for `identity`; undefined before one was tried, null when it failed. */
export function cachedVideoPoster(identity: string): VideoPoster | null | undefined {
  return posters.get(identity);
}

/** A poster is drawn only for a video that is here already and small enough to play inline. */
export function videoPosterEligible(source: Pick<ViewerSource, "sizeBytes">, available: boolean): boolean {
  return available && source.sizeBytes > 0 && source.sizeBytes <= INLINE_ATTACHMENT_MAX_BYTES;
}

/** Reads the local file and draws its first frame; null when it cannot be decoded in time. */
export async function takeVideoPoster(identity: string, source: ViewerSource, live: () => boolean): Promise<VideoPoster | null> {
  const known = posters.get(identity);
  if (known !== undefined) return known;
  let objectUrl: string | null = null;
  try {
    const bytes = await source.load();
    if (!live() || bytes.byteLength === 0 || bytes.byteLength > INLINE_ATTACHMENT_MAX_BYTES) return null;
    objectUrl = URL.createObjectURL(new Blob([bytes], { type: previewBlobType(source.fileName, source.mediaType, "video") }));
    const poster = await frameOf(objectUrl);
    if (poster !== null) posters.set(identity, poster);
    return live() ? poster : null;
  } catch {
    return null;
  } finally {
    if (objectUrl !== null) URL.revokeObjectURL(objectUrl);
  }
}

function frameOf(url: string): Promise<VideoPoster | null> {
  return new Promise((resolve) => {
    const video = document.createElement("video");
    video.muted = true;
    video.preload = "auto";
    video.playsInline = true;
    const finish = (poster: VideoPoster | null) => {
      window.clearTimeout(timer);
      video.removeAttribute("src");
      video.load();
      resolve(poster);
    };
    const timer = window.setTimeout(() => finish(null), POSTER_TIMEOUT_MS);
    video.addEventListener("error", () => finish(null), { once: true });
    video.addEventListener("loadedmetadata", () => {
      const end = Number.isFinite(video.duration) ? video.duration : POSTER_TIME_S;
      video.currentTime = Math.min(POSTER_TIME_S, Math.max(0, end / 2));
    }, { once: true });
    video.addEventListener("seeked", () => {
      const { videoWidth: width, videoHeight: height } = video;
      if (width === 0 || height === 0) return finish(null);
      const scale = Math.min(1, POSTER_EDGE_PX / Math.max(width, height));
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(width * scale));
      canvas.height = Math.max(1, Math.round(height * scale));
      const context = canvas.getContext("2d");
      if (context === null) return finish(null);
      context.drawImage(video, 0, 0, canvas.width, canvas.height);
      finish({ url: canvas.toDataURL("image/jpeg", 0.8), width, height,
        duration: Number.isFinite(video.duration) && video.duration > 0 ? video.duration : null });
    }, { once: true });
    video.src = url;
  });
}
