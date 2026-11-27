import { gifProviderPage } from "../../bridge/gifProviderBridge";
import type { GifPage, GifPageQuery } from "./gifProvider";

/** One GIPHY page requested through Rust, where the saved key stays. */
export function fetchGiphyPage(
  query: GifPageQuery,
  mode: "search" | "trending",
): Promise<GifPage> {
  return gifProviderPage({
    provider: "giphy",
    mode,
    query: query.query,
    offset: query.offset,
    rating: query.rating,
    locale: query.locale,
  });
}
