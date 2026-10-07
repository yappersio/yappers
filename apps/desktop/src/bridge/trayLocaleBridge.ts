import { invoke, isTauri } from "@tauri-apps/api/core";
import type { Locale } from "../i18n/locale";

/** Best effort native presentation, using the UI's already resolved device locale. */
export async function syncTrayLocale(locale: Locale): Promise<void> {
  if (typeof window === "undefined" || !isTauri() ||
    (import.meta.env.DEV && import.meta.env.VITE_HUB_PREVIEW === "1")) return;
  try {
    await invoke("set_tray_locale", { locale });
  } catch {
    // Native menu availability must not interrupt language selection or startup.
  }
}
