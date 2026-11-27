import { fetchGiphyPage } from "./giphyClient";
import { previewGiphyImage } from "./giphyPreview";
import { pickerGiphyRating, type GiphyRatingCode } from "./giphyRating";
import type { GifPageQuery, GifProvider, GifResult } from "./gifProvider";

/** The shortest GIPHY query that searches; below it the picker shows trending. */
export const GIPHY_MIN_QUERY = 2;

export const giphyProvider: GifProvider = {
  id: "giphy",
  name: "GIPHY",
  minQuery: GIPHY_MIN_QUERY,
  search: (query: GifPageQuery) => fetchGiphyPage(query, "search"),
  trending: (query: GifPageQuery) => fetchGiphyPage(query, "trending"),
  toUrl: (gif: GifResult, kind) => kind === "animated" ? gif.animatedUrl : gif.stillUrl,
  previewUrl: (gif, reducedMotion) =>
    previewGiphyImage(reducedMotion ? gif.stillUrl : gif.animatedUrl),
  rating: (spaceId): Promise<GiphyRatingCode> => pickerGiphyRating(spaceId),
};
