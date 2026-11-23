import { giphyApiKey } from "./giphyConfig";
import { previewGiphyPage } from "./giphyPreview";
import { giphyMediaUrl } from "./giphyUrl";

/** One GIF page's size; no infinite scroll, so the beta key's hourly calls last. */
export const GIPHY_PAGE_SIZE = 24;
/** The shortest query that searches; below it the tab shows trending. */
export const GIPHY_MIN_QUERY = 2;
/** The query's character bound, as the API takes it. */
export const GIPHY_MAX_QUERY = 100;

export interface GiphyGifResult {
  id: string;
  title: string;
  animatedUrl: string;
  stillUrl: string;
  width: number;
  height: number;
}

export type GiphyPage =
  | { state: "ready"; items: GiphyGifResult[]; nextOffset: number | null }
  | { state: "empty" }
  | { state: "offline" }
  | { state: "unavailable" }
  | { state: "rateLimited"; retryAtMs: number };

export interface GiphyRequest {
  query: string;
  offset: number;
  rating: string;
  locale: string;
  signal: AbortSignal;
}

type FetchLike = typeof fetch;

const BASE = "https://api.giphy.com/v1/gifs";

/** The ISO 639-1 language GIPHY names its captions in; `pt-BR` asks for `pt`. */
const GIPHY_LANGUAGES = new Set(["en", "tr", "de", "es", "fr", "pt"]);

function language(locale: string): string | null {
  const base = locale.toLowerCase().split("-")[0] ?? "";
  return GIPHY_LANGUAGES.has(base) ? base : null;
}

function parseItem(value: unknown): GiphyGifResult | null {
  if (typeof value !== "object" || value === null) return null;
  const item = value as Record<string, unknown>;
  const id = typeof item.id === "string" ? item.id : "";
  const title = typeof item.title === "string" ? item.title : "";
  const images = item.images as Record<string, unknown> | undefined;
  const fixed = images?.fixed_height as Record<string, unknown> | undefined;
  const still = images?.fixed_height_still as Record<string, unknown> | undefined;
  const animatedUrl = typeof fixed?.url === "string" ? giphyMediaUrl(fixed.url, "animated") : null;
  const stillUrl = typeof still?.url === "string" ? giphyMediaUrl(still.url, "still") : null;
  const width = Number(fixed?.width);
  const height = Number(fixed?.height);
  if (!/^[A-Za-z0-9]{1,64}$/u.test(id) || animatedUrl === null || stillUrl === null
    || !Number.isInteger(width) || !Number.isInteger(height)
    || width < 1 || height < 1 || width > 4096 || height > 4096) return null;
  return { id, title: title.slice(0, 200), animatedUrl, stillUrl, width, height };
}

/**
 * One trending or search request. No key means no request at all: the tab
 * says GIFs are unavailable. The key rides only in the request URL, never in
 * an error, a log line or a message.
 */
export async function fetchGiphyPage(
  request: GiphyRequest,
  fetchImpl: FetchLike = fetch,
  key: string = giphyApiKey(),
): Promise<GiphyPage> {
  if (import.meta.env.VITE_HUB_PREVIEW === "1") {
    return previewGiphyPage(Math.max(0, request.offset), request.query);
  }
  if (key === "") return { state: "unavailable" };
  const searching = [...request.query].length >= GIPHY_MIN_QUERY;
  const params = new URLSearchParams({
    api_key: key,
    limit: String(GIPHY_PAGE_SIZE),
    offset: String(Math.max(0, request.offset)),
    rating: request.rating,
  });
  if (searching) params.set("q", [...request.query].slice(0, GIPHY_MAX_QUERY).join(""));
  const lang = language(request.locale);
  if (lang !== null) params.set("lang", lang);
  let response: Response;
  try {
    response = await fetchImpl(`${BASE}/${searching ? "search" : "trending"}?${params}`, {
      credentials: "omit",
      cache: "no-store",
      referrerPolicy: "no-referrer",
      signal: request.signal,
    });
  } catch (error) {
    if (error instanceof DOMException && error.name === "AbortError") throw error;
    return { state: "offline" };
  }
  if (response.status === 403) return { state: "unavailable" };
  if (response.status === 429) {
    const retryAfter = Number(response.headers.get("Retry-After"));
    return {
      state: "rateLimited",
      retryAtMs: Date.now() + (Number.isFinite(retryAfter) && retryAfter > 0 ? retryAfter : 60) * 1_000,
    };
  }
  if (!response.ok) return { state: response.status >= 500 ? "offline" : "unavailable" };
  let body: unknown;
  try {
    body = await response.json();
  } catch {
    return { state: "unavailable" };
  }
  if (typeof body !== "object" || body === null) return { state: "unavailable" };
  const data = body as { meta?: { status?: unknown; msg?: unknown }; data?: unknown };
  const status = Number(data.meta?.status);
  if (status === 429 || data.meta?.msg === "RATE_LIMIT_EXCEEDED") {
    return { state: "rateLimited", retryAtMs: Date.now() + 60_000 };
  }
  if (status !== 200 || !Array.isArray(data.data)) return { state: "unavailable" };
  const items = data.data.map(parseItem).filter((item): item is GiphyGifResult => item !== null);
  if (items.length === 0 && data.data.length > 0) return { state: "unavailable" };
  if (items.length === 0) return { state: "empty" };
  return {
    state: "ready",
    items,
    nextOffset: data.data.length === GIPHY_PAGE_SIZE ? request.offset + GIPHY_PAGE_SIZE : null,
  };
}
