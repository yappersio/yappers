// The preview harness's offline GIPHY layer (design slice D9): a received GIF
// shows a local placeholder image, so a capture never calls GIPHY's CDN.

import previewGif from "./preview-gif.png";

/** A local image for a preview GIPHY reference; `null` outside the preview. */
export function previewGiphyImage(_animatedUrl: string): string | null {
  if (import.meta.env.VITE_HUB_PREVIEW !== "1") return null;
  return previewGif;
}
