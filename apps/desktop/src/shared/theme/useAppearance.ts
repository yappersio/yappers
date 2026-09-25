// Reading the look in code (design-system 2.9). Feature code never branches on
// the experience; the picker's inputs go through `applyPickerInput` and
// never build selections by hand.

import { useStore } from "zustand";

import type { MessageCatalog } from "../../i18n/types";

import type { AppearanceDocument } from "../../state/appearance/appearanceSchema";
import { appearanceStore, type AppearanceState } from "../../state/appearance/appearanceStore";
import { appliedAppearanceStore, type EffectiveAppearance } from "./applyAppearance";
import type { LookId } from "./experiences";

export interface AppearanceView {
  /** The document on screen: the preview while one is pending, else the committed one. */
  document: AppearanceDocument;
  committed: AppearanceDocument;
  preview: AppearanceDocument | null;
  /** What `<html>` shows right now. */
  effective: EffectiveAppearance;
  /**
   * Effective reductions: motion is reduced by the OS or the user's choice;
   * transparency is reduced whenever surfaces are solid (the user's Solid,
   * the OS setting or forced colours), so no baked glass layer is built.
   */
  reduced: { motion: boolean; transparency: boolean };
  saveFailed: boolean;
  previewPatch: AppearanceState["previewPatch"];
  commitPreview: AppearanceState["commitPreview"];
  rollbackPreview: AppearanceState["rollbackPreview"];
  pick: AppearanceState["pick"];
  reset: AppearanceState["reset"];
}

export function useAppearance(): AppearanceView {
  const committed = useStore(appearanceStore, (state) => state.committed);
  const preview = useStore(appearanceStore, (state) => state.preview);
  const saveFailed = useStore(appearanceStore, (state) => state.saveFailed);
  const effective = useStore(appliedAppearanceStore, (state) => state.effective);
  const actions = appearanceStore.getState();
  return {
    document: preview ?? committed,
    committed,
    preview,
    effective,
    reduced: { motion: effective.motion === "reduced", transparency: effective.material === "solid" },
    saveFailed,
    previewPatch: actions.previewPatch,
    commitPreview: actions.commitPreview,
    rollbackPreview: actions.rollbackPreview,
    pick: actions.pick,
    reset: actions.reset,
  };
}

/** A look's display label: the experience name, and a derived scheme's translated variant. */
export function lookLabel(
  copy: Pick<MessageCatalog["appearance"], "looks" | "lookSeparator">,
  look: LookId,
): string {
  const entry: { name: string; variant?: string } = copy.looks[look];
  return entry.variant === undefined ? entry.name : `${entry.name}${copy.lookSeparator}${entry.variant}`;
}
