// The app icon follows the look (lane app-icon, 2026-11-19). One host command
// takes a look id, or null for the default icon; the host owns the per-platform
// switch (windows and macOS dock on desktop, launcher aliases on Android,
// alternate icons on iOS). Every call is best effort: the preview, tests and a
// web build have no host, and a refused icon never becomes an app error.

import { invoke } from "@tauri-apps/api/core";

import type { LookId } from "../shared/theme/experiences";

/** Asks the host to show `look`'s icon, or the default icon for `null`. */
export async function setAppIconLook(look: LookId | null): Promise<void> {
  try {
    await invoke("set_app_icon", { look });
  } catch {
    // No native host, or the platform refused the change: keep the current icon.
  }
}
