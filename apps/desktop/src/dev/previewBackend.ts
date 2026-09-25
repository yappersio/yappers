// Dev-only preview entry (`npm run dev:preview`): before the app mounts,
// installs the mocked Tauri backend from `e2e/preview` for the scenario the
// URL names, marks the theme the future theme engine will read, and opens the
// product route the URL names once the account is active. `main.tsx` imports
// this module dynamically and only when `import.meta.env.DEV` and the
// preview mode's `VITE_HUB_PREVIEW` flag are both set, so a production build
// never contains it.
//
// URL parameters: `scenario` (see e2e/preview/scenarios.mjs), `route` (a
// product route such as `/spaces/<spaceId>/channels/<channelId>`), `theme`
// (a theme id, set as `data-theme` on `<html>`), `delay` (milliseconds every
// read waits) and `clock=live` (keep the real clock).

import { installPreviewBackend, resolvePreviewScenario } from "../../e2e/preview/index.mjs";
import { productRouter } from "../app/router/router";
import {
  productLocationState,
  productRoutePaths,
  readProductLocationAccount,
} from "../app/router/routeDescriptors";

const THEME_ID_PATTERN = /^[a-z0-9][a-z0-9-]{0,39}$/u;
const MAX_DELAY_MS = 600_000;

function parseDelay(value: string | null): number | null {
  if (value === null || !/^\d+$/u.test(value)) return null;
  return Math.min(Number(value), MAX_DELAY_MS);
}

/**
 * The account activation navigates the product router to `/home` with the
 * account's location state; the first such navigation is replaced by
 * `route`, carrying the same state, so any screen opens directly.
 */
function openRouteOnActivation(route: string): void {
  const unsubscribe = productRouter.subscribe((state) => {
    const accountId = readProductLocationAccount(state.location.state);
    if (accountId === null || state.location.pathname !== productRoutePaths.home) return;
    unsubscribe();
    queueMicrotask(() => {
      void productRouter.navigate(route, {
        replace: true,
        state: productLocationState(accountId),
      });
    });
  });
}

export function installPreview(): void {
  const params = new URLSearchParams(window.location.search);
  const theme = params.get("theme");
  if (theme !== null && THEME_ID_PATTERN.test(theme)) {
    document.documentElement.dataset.theme = theme;
  }
  const { defaultRoute } = installPreviewBackend({
    scenario: resolvePreviewScenario(params.get("scenario")),
    delayMs: parseDelay(params.get("delay")),
    liveClock: params.get("clock") === "live",
  });
  const route = params.get("route") ?? defaultRoute;
  if (route !== null && route.startsWith("/") && route !== productRoutePaths.home) {
    openRouteOnActivation(route);
  }
}
