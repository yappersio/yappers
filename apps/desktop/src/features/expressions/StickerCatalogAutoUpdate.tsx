import { useEffect } from "react";

import { useStickerCatalogSettings } from "./stickerCatalogSettings";
import { runStickerCatalogAutoUpdate } from "./stickerCatalogUpdates";

/** How often a long-running app re-checks whether the daily check is due. */
const WAKE_MS = 60 * 60 * 1000;
/** Let the shell and its first reads settle; never race application startup. */
const FIRST_DELAY_MS = 60 * 1000;

/**
 * The optional daily sticker pack update. Mounted only once the account is
 * ready and its shell is on screen, so nothing is fetched at startup before a
 * person is in the app. The switch is off by default; when on, at most one
 * attempt is made per day and a missing privacy answer never prompts.
 */
export function StickerCatalogAutoUpdate({ accountId }: { accountId: string }) {
  const autoUpdate = useStickerCatalogSettings((state) => state.preferences.autoUpdate);

  useEffect(() => {
    useStickerCatalogSettings.getState().reload();
  }, [accountId]);

  useEffect(() => {
    if (!autoUpdate) return undefined;
    let live = true;
    const check = () => {
      if (!live) return;
      void runStickerCatalogAutoUpdate().catch(() => undefined);
    };
    const first = window.setTimeout(check, FIRST_DELAY_MS);
    const timer = window.setInterval(check, WAKE_MS);
    return () => {
      live = false;
      window.clearTimeout(first);
      window.clearInterval(timer);
    };
  }, [accountId, autoUpdate]);

  return null;
}
