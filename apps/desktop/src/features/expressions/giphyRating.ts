import { scopedGiphyRating } from "../../bridge/scopedExpressionsBridge";

/** A GIPHY content rating code. */
export type GiphyRatingCode = "g" | "pg" | "pg-13";

/** A DM's rating: no Space sets one. */
export const DM_GIPHY_RATING: GiphyRatingCode = "pg-13";

/**
 * The rating the picker sends on every GIPHY request (review H4): the
 * Space's own when it writes into a Space, PG-13 in a DM. A Space whose
 * rating cannot be read gets G, the strictest, never no rating.
 */
export async function pickerGiphyRating(
  spaceId: string | undefined,
  read: (spaceId: string) => Promise<GiphyRatingCode> = scopedGiphyRating,
): Promise<GiphyRatingCode> {
  if (spaceId === undefined) return DM_GIPHY_RATING;
  try {
    return await read(spaceId);
  } catch {
    return "g";
  }
}
