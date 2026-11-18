// The Appearance page's actions on the device theme: preview a file, keep it
// (which persists it), cancel back to the installed one, remove it, and make
// the current look's colours a theme for export. The store itself is
// `shared/theme/themeState.ts`, because applyAppearance.ts must read it while
// writing the look without importing the Appearance page.
//
// A preview is reversible like every other Appearance preview: it writes the
// theme straight away, asks the appearance store for the theme's look, and
// Keep/Cancel use the same bar as material, density and pack settings. Cancel
// and leaving the page roll the appearance preview back and clear every
// inline theme property.

import { useSyncExternalStore } from "react";

import type { PickerChoice } from "./appearanceSchema";
import { appearanceStore, currentDocument } from "./appearanceStore";
import {
  appliedAppearanceStore,
  applyAppearanceToDocument,
  readAppearanceEnv,
} from "../../shared/theme/applyAppearance";
import { rollbackInstantly } from "../../shared/theme/experienceSwitch";
import type { LookId } from "../../shared/theme/experiences";
import { loadLookTokens } from "../../shared/theme/lookTokens";
import {
  byteLength,
  parseTheme,
  themeFromLook,
  THEME_MAX_BYTES,
  validateTheme,
  type ThemeFile,
  type ThemeResult,
} from "../../shared/theme/themeData";
import {
  clearStoredTheme,
  currentTheme,
  themeStateStore,
  writeStoredTheme,
  type ThemeState,
  type ThemeStateStore,
} from "../../shared/theme/themeState";
import { accountStorage } from "../../shared/storage/scopedStorage";

export type { ThemeState } from "../../shared/theme/themeState";

export interface ThemeActions {
  /** Show `theme` on screen and request its base look; nothing is persisted. */
  preview(theme: ThemeFile): void;
  /** Persist the previewed theme; false when storage refused it. */
  commitPreview(): boolean;
  /** Drop the preview and restore the installed theme (or none), cancelling the look preview too. */
  rollbackPreview(): void;
  /** Remove the installed theme from this device; false when storage refused it. */
  remove(): boolean;
  /** Reset Appearance's view of the theme: drop preview and installed theme. */
  reset(): boolean;
}

export interface ThemeActionOptions {
  state: ThemeStateStore;
  storage: () => Storage | null;
  /** Put the current store state on `<html>`. */
  apply(): void;
  previewSelection(choice: PickerChoice): void;
  rollbackSelection(): void;
  currentLook(): LookId;
}

export function themeLook(theme: Pick<ThemeFile, "base" | "scheme">): LookId {
  return `${theme.base}-${theme.scheme}` as LookId;
}

export function themeChoice(theme: Pick<ThemeFile, "base" | "scheme">): PickerChoice {
  return {
    selection: { kind: "fixed", look: themeLook(theme) },
    schemePreference: theme.scheme,
  };
}

export function createThemeActions(options: ThemeActionOptions): ThemeActions {
  const report = (storage: Storage | null, saved: boolean): boolean => {
    options.state.setState({ saveFailed: storage !== null && !saved });
    return storage === null || saved;
  };
  const remove = (): boolean => {
    const storage = options.storage();
    const saved = clearStoredTheme(storage);
    options.state.setState({ installed: null, preview: null });
    options.apply();
    return report(storage, saved);
  };
  return {
    preview(theme) {
      options.state.setState({ preview: theme });
      if (options.currentLook() === themeLook(theme)) options.apply();
      else options.previewSelection(themeChoice(theme));
    },
    commitPreview() {
      const preview = options.state.getState().preview;
      if (preview === null) return true;
      const storage = options.storage();
      const saved = writeStoredTheme(preview, storage);
      options.state.setState({ installed: preview, preview: null });
      options.apply();
      return report(storage, saved);
    },
    rollbackPreview() {
      if (options.state.getState().preview === null) return;
      options.state.setState({ preview: null });
      options.rollbackSelection();
      options.apply();
    },
    remove,
    reset: remove,
  };
}

function applyOnScreen(): void {
  applyAppearanceToDocument(currentDocument(appearanceStore.getState()), readAppearanceEnv(window));
}

export const themeActions: ThemeActions = createThemeActions({
  state: themeStateStore,
  storage: () => accountStorage,
  apply: applyOnScreen,
  previewSelection: (choice) => appearanceStore.getState().previewPatch(choice),
  // Cancelling a theme must cancel a look switch it already asked for, not
  // only clear the store; otherwise a slow preview could land after Cancel.
  rollbackSelection: () => rollbackInstantly(),
  currentLook: () => appliedAppearanceStore.getState().effective.look,
});

export function useThemeState<Selected>(selector: (state: ThemeState) => Selected): Selected {
  // The same snapshot on the server: a server render (and a settings test)
  // sees the theme the module already loaded from storage, not the store's
  // construction-time default.
  const snapshot = () => selector(themeStateStore.getState());
  return useSyncExternalStore(themeStateStore.subscribe, snapshot, snapshot);
}

/** The theme on screen: the preview while one is pending, else the installed one. */
export function activeTheme(): ThemeFile | null {
  return currentTheme(themeStateStore.getState());
}

/** Parse, then validate against the file's own base look: shape, values, cycle, contrast. */
export async function validateThemeText(source: string): Promise<ThemeResult> {
  if (byteLength(source) > THEME_MAX_BYTES) {
    return { ok: false, error: { code: "size" } };
  }
  let value: unknown;
  try {
    value = JSON.parse(source);
  } catch {
    return { ok: false, error: { code: "json" } };
  }
  const parsed = parseTheme(value);
  if (!parsed.ok) return parsed;
  return validateTheme(parsed.theme, await loadLookTokens(themeLook(parsed.theme)));
}

/** The installed theme's colours as a file, or the current look's complete colours. */
export async function themeToExport(
  look: LookId,
  fallbackName: string,
  author: string,
): Promise<ThemeFile> {
  const active = activeTheme();
  if (active !== null) return active;
  return themeFromLook(look, await loadLookTokens(look), fallbackName, author);
}

/**
 * Startup safety net: a stored theme is syntax-checked synchronously at load;
 * this confirms it still meets the base look's contrast floors. A file that
 * does not is dropped rather than kept in a state the importer would refuse.
 */
export async function revalidateInstalledTheme(): Promise<void> {
  const installed = themeStateStore.getState().installed;
  if (installed === null) return;
  let tokens;
  try {
    tokens = await loadLookTokens(themeLook(installed));
  } catch {
    return;
  }
  const result = validateTheme(installed, tokens);
  if (result.ok || themeStateStore.getState().installed !== installed) return;
  themeStateStore.setState({ installed: null, saveFailed: false });
  clearStoredTheme(accountStorage);
  applyOnScreen();
}
