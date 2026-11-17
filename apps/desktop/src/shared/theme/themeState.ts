// The device's installed theme and the one being previewed. The boot script
// reads the same `hub.theme.v1` key before first paint; this module reads it
// once at load so the first React paint already agrees with what is on screen.
//
// A stored file is syntax-checked here (parseTheme): a broken or unknown file
// is ignored, never applied. Contrast is checked when a file is imported and
// re-checked after startup by `revalidateInstalledTheme` in themeStore.

import { createStore, type StoreApi } from "zustand/vanilla";

import { parseTheme, THEME_MAX_BYTES, THEME_STORAGE_KEY, type ThemeFile } from "./themeData";

export interface ThemeState {
  installed: ThemeFile | null;
  preview: ThemeFile | null;
  /** A write failed on a device that has storage (a private window does not count). */
  saveFailed: boolean;
}

export type ThemeStateStore = StoreApi<ThemeState>;

export function currentTheme(state: Pick<ThemeState, "installed" | "preview">): ThemeFile | null {
  return state.preview ?? state.installed;
}

export function browserThemeStorage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

function byteLength(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

/** The stored theme, or null when absent, oversized, malformed or unknown. */
export function readStoredTheme(storage: Storage | null = browserThemeStorage()): ThemeFile | null {
  if (storage === null) return null;
  let serialized: string | null;
  try {
    serialized = storage.getItem(THEME_STORAGE_KEY);
  } catch {
    return null;
  }
  if (serialized === null || byteLength(serialized) > THEME_MAX_BYTES) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(serialized);
  } catch {
    return null;
  }
  const result = parseTheme(parsed);
  return result.ok ? result.theme : null;
}

/** Writes the compact form; false when storage refused it. */
export function writeStoredTheme(theme: ThemeFile, storage: Storage | null = browserThemeStorage()): boolean {
  if (storage === null) return false;
  const serialized = JSON.stringify(theme);
  if (byteLength(serialized) > THEME_MAX_BYTES) return false;
  try {
    storage.setItem(THEME_STORAGE_KEY, serialized);
    return true;
  } catch {
    return false;
  }
}

/** Removes the stored theme; false when storage refused or is absent. */
export function clearStoredTheme(storage: Storage | null = browserThemeStorage()): boolean {
  if (storage === null) return false;
  try {
    storage.removeItem(THEME_STORAGE_KEY);
    return true;
  } catch {
    return false;
  }
}

export function createThemeState(installed: ThemeFile | null = null): ThemeStateStore {
  return createStore<ThemeState>()(() => ({ installed, preview: null, saveFailed: false }));
}

/** The app's one theme state; read by applyAppearance.ts and the Appearance page. */
export const themeStateStore = createThemeState(readStoredTheme());
