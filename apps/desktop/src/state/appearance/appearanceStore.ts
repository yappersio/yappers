// The appearance store (design-system 2.3): the committed device document and
// an optional preview, with today's preview contract. There is no hydration
// state: the document is read synchronously when this module loads, before
// the first render, and already matches what the boot script applied.
//
// The store only holds documents. Putting a document on screen (classes,
// attributes, the switch transition) is `shared/theme/experienceSwitch.ts`'s
// job; `AppearanceProvider` connects the two.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import { DEFAULT_APPEARANCE, type AppearanceDocument, type PickerChoice } from "./appearanceSchema";
import { readAppearanceWithState, writeAppearance } from "./appearanceStorage";

export type AppearancePatch = Partial<Omit<AppearanceDocument, "version">>;

export interface AppearanceState {
  committed: AppearanceDocument;
  preview: AppearanceDocument | null;
  /** True after a write failed; the in-memory document stays in use. */
  saveFailed: boolean;
  /** True when this device had no stored document at startup. */
  firstRun: boolean;
  previewPatch(patch: AppearancePatch): void;
  commitPreview(): void;
  rollbackPreview(): void;
  reset(): void;
  /** Commits the preview with this selection and scheme preference, and sets `pickedAt`. */
  pick(choice: PickerChoice): void;
  /** The graphics safety check (design-system 2.11): commits without setting `pickedAt`. */
  autoTune(values: { material: "tinted"; ambient: "low" }): void;
}

export interface AppearanceStoreOptions {
  storage: () => Storage | null;
  now: () => number;
}

/**
 * A user setting material or ambient clears that control's automatic flag,
 * so the "Chosen for this device's graphics" note never returns after the
 * user's own choice.
 */
function clearTunedFlags(base: AppearanceDocument, patch: AppearancePatch): AppearanceDocument {
  const next: AppearanceDocument = { ...base, ...patch, version: 1 };
  if (patch.autoTuned !== undefined) return next;
  return {
    ...next,
    autoTuned: {
      material: patch.material === undefined ? base.autoTuned.material : false,
      ambient: patch.ambient === undefined ? base.autoTuned.ambient : false,
    },
  };
}

export function createAppearanceStore(options: AppearanceStoreOptions): StoreApi<AppearanceState> {
  const initial = readAppearanceWithState(options.storage());
  return createStore<AppearanceState>()((set, get) => {
    const commit = (document: AppearanceDocument) => {
      const saved = writeAppearance(document, options.storage());
      set({ committed: document, preview: null, saveFailed: !saved });
    };
    return {
      committed: initial.document,
      preview: null,
      saveFailed: false,
      firstRun: initial.fresh,
      previewPatch(patch) {
        const { committed, preview } = get();
        set({ preview: clearTunedFlags(preview ?? committed, patch) });
      },
      commitPreview() {
        const { preview } = get();
        if (preview !== null) commit(preview);
      },
      rollbackPreview() {
        if (get().preview !== null) set({ preview: null });
      },
      reset() {
        commit({ ...DEFAULT_APPEARANCE, pickedAt: get().committed.pickedAt });
      },
      pick(choice) {
        const { committed, preview } = get();
        commit({
          ...(preview ?? committed),
          selection: choice.selection,
          schemePreference: choice.schemePreference,
          pickedAt: options.now(),
        });
      },
      autoTune(values) {
        const { committed, preview } = get();
        const tuned = {
          material: values.material,
          ambient: values.ambient,
          autoTuned: { material: true, ambient: true },
        };
        // Without storage (a private window) the check reruns every launch: no failure to report.
        const storage = options.storage();
        const saved = writeAppearance({ ...committed, ...tuned }, storage);
        set({
          committed: { ...committed, ...tuned },
          preview: preview === null ? null : { ...preview, ...tuned },
          saveFailed: storage !== null && !saved,
        });
      },
    };
  });
}

export const appearanceStore = createAppearanceStore({
  storage: () => {
    try {
      return typeof window === "undefined" ? null : window.localStorage;
    } catch {
      return null;
    }
  },
  now: () => Date.now(),
});

export function useAppearanceStore<Selected>(selector: (state: AppearanceState) => Selected): Selected {
  return useStore(appearanceStore, selector);
}

/** The document on screen: the preview while one is pending, else the committed one. */
export function currentDocument(state: AppearanceState): AppearanceDocument {
  return state.preview ?? state.committed;
}
