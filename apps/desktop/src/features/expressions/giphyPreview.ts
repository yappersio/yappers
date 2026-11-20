// The preview harness's offline GIPHY layer (design slice D9). The picker and
// every received GIF show local placeholder images, so a capture never calls
// GIPHY; a production build keeps the real client and the real CDN URLs.

import previewGif from "./preview-gif.png";
import type { GiphyGifResult, GiphyPage } from "./giphyClient";

const PREVIEW_ITEMS: GiphyGifResult[] = [
  "A waving crab",
  "Kitten typing",
  "Coffee toast",
  "Train window",
  "Neon alley",
  "Dancing dots",
  "High five",
  "Rainy window",
  "Sleepy cat",
  "Confetti",
  "Saxophone",
  "Late train",
].map((title, index) => ({
  id: `preview${index + 1}`,
  title,
  animatedUrl: `https://media.giphy.com/media/preview${index + 1}/giphy.gif`,
  stillUrl: `https://media.giphy.com/media/preview${index + 1}/giphy.png`,
  width: 160,
  height: 120,
}));

/** The fake page `fetchGiphyPage` answers in the preview build. */
export function previewGiphyPage(offset: number, query: string): GiphyPage {
  const result = query === "" ? PREVIEW_ITEMS : PREVIEW_ITEMS.filter((item) =>
    item.title.toLocaleLowerCase("en").includes(query.toLocaleLowerCase("en")),
  );
  if (result.length === 0) return { state: "empty" };
  return {
    state: "ready",
    items: result.slice(offset, offset + 24),
    nextOffset: offset + 24 < result.length ? offset + 24 : null,
  };
}

/** A local image for a preview GIPHY reference; `null` outside the preview. */
export function previewGiphyImage(_animatedUrl: string): string | null {
  if (import.meta.env.VITE_HUB_PREVIEW !== "1") return null;
  return previewGif;
}
