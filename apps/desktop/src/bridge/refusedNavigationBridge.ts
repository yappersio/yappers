// A navigation of the main window the host refused (`navigation_guard.rs`): the app's webview
// never shows another site's page. A refused top-level web address comes here so the page can
// offer it through the confirmed link opener instead (`RefusedNavigationOwner.tsx`).

import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { isOpenableUrl } from "./linkOpenerBridge";

/** `navigation_guard::REFUSED_NAVIGATION_EVENT`. */
export const REFUSED_NAVIGATION_EVENT = "navigation-refused";

/** The link parser's own bound on an address (`linkSyntax.ts`). */
const MAX_URL_CHARS = 4_096;

/** The refused address, or null when the payload is no web address the app may offer. */
export function parseRefusedNavigation(payload: unknown): string | null {
  if (typeof payload !== "string" || payload.length > MAX_URL_CHARS) return null;
  return isOpenableUrl(payload) ? payload : null;
}

/** Hands on every well-formed refused address. */
export function listenForRefusedNavigation(onUrl: (url: string) => void): Promise<UnlistenFn> {
  return listen<unknown>(REFUSED_NAVIGATION_EVENT, (event) => {
    const url = parseRefusedNavigation(event.payload);
    if (url !== null) onUrl(url);
  });
}
