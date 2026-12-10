// How a YouTube card plays. Windows, Linux and Android play the privacy-enhanced player directly.
// Where the app's own origin gives YouTube no usable Referer (Apple's webviews), YouTube plays
// inside the https wrapper page on yappers.io, but only while that page is really there; until
// the site is published the domain redirects away, and the card opens the browser instead.

import { linkVideoWrapperAvailable } from "../../bridge/linkVideoBridge";

export type YoutubeRoute = "direct" | "wrapper" | "browser";

/** Apple webviews (macOS, iOS, iPadOS) cannot embed YouTube from the app's own origin. */
export function needsVideoWrapper(userAgent: string = typeof navigator === "undefined" ? "" : navigator.userAgent): boolean {
  return /Macintosh|Mac OS X|iPhone|iPad|iPod/u.test(userAgent);
}

/** The route for one play; `wrapperAvailable` is only asked where the wrapper is needed. */
export async function youtubeRoute(
  needsWrapper: boolean,
  wrapperAvailable: () => Promise<boolean> = linkVideoWrapperAvailable,
): Promise<YoutubeRoute> {
  if (!needsWrapper) return "direct";
  return (await wrapperAvailable()) ? "wrapper" : "browser";
}
