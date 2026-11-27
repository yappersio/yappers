import type { GiphyRatingCode } from "./giphyRating";

/** One GIF a provider returned, already bounded and ready for a message. */
export interface GifResult {
  id: string;
  title: string;
  animatedUrl: string;
  stillUrl: string;
  width: number;
  height: number;
}

/** A page's outcome. `unavailable` also means no key is saved. */
export type GifPage =
  | { state: "ready"; items: GifResult[]; nextOffset: number | null }
  | { state: "empty" }
  | { state: "offline" }
  | { state: "unavailable" }
  | { state: "rateLimited"; retryAtMs: number };

export interface GifPageQuery {
  query: string;
  offset: number;
  rating: string;
  locale: string;
}

/**
 * The seam every GIF provider implements. Adding a provider is one file with
 * this interface plus one entry in `gifProviderRegistry.ts`; the picker and
 * Settings read only this interface.
 */
export interface GifProvider {
  id: string;
  name: string;
  /** The shortest query that searches; below it the picker shows trending. */
  minQuery: number;
  search(query: GifPageQuery): Promise<GifPage>;
  trending(query: GifPageQuery): Promise<GifPage>;
  /** The canonical media URL a message carries for this rendition. */
  toUrl(gif: GifResult, kind: "animated" | "still"): string;
  /** The local preview-harness image, or null outside the preview build. */
  previewUrl(gif: GifResult, reducedMotion: boolean): string | null;
  /** The rating every request sends; a Space's own, or the provider default. */
  rating(spaceId: string | undefined): Promise<GiphyRatingCode>;
}
