// Applies a look named by the preview URL (`?look=`, or its `theme=` alias)
// or by a runtime `window.__HUB_PREVIEW__.setLook` call, through P1A's real
// appearance pipeline.
//
// `seedPreviewLook` runs before the app mounts and writes straight to
// `appearanceStore`. Seeding `localStorage["hub.appearance.v1"]` alone is
// not enough: `main.tsx`'s static `import { mountDesktopApp }` (and so
// `appearanceStore`'s whole transitive import graph, `HubMotionProvider`
// among it) fully evaluates before this module's *dynamic* import even
// starts, and the store reads storage once, at that first evaluation --
// long before any preview code could seed it. `appearanceStore` is the
// same singleton either way (ESM caches the module), so mutating it
// directly, before `mountDesktopApp` is called, reaches
// `AppearanceProvider`'s mount effect in time; that effect applies
// whatever the store holds by then, not what the DOM already shows.
//
// `switchPreviewLook` is for a later, live change (a scenario step, or the
// devtools console): it goes through the real `switchLook` transition,
// exactly like the experience picker does, so the `experience-switch`
// motion check exercises the real thing.
//
// `seedPreviewLook` also applies the document to `<html>` directly
// (`applyAppearanceToDocument`), not just to the store: `AppearanceProvider`
// is what reacts to store changes for the normal app shell, but a
// `gallery-*` scenario mounts `TokenGallery` on its own, with no
// `AppearanceProvider` in its tree, so nothing would otherwise read the
// seeded document back out of the store. Applying it directly works for
// both: the normal app re-applies the same (already-committed) document
// again once `AppearanceProvider` mounts, which is redundant but harmless.

import { applyAppearanceToDocument, readAppearanceEnv } from "../shared/theme/applyAppearance";
import { switchLook } from "../shared/theme/experienceSwitch";
import { isLookId, LOOKS, type LookId } from "../shared/theme/experiences";
import { appearanceStore, currentDocument } from "../state/appearance/appearanceStore";
import type { PickerChoice } from "../state/appearance/appearanceSchema";

function fixedChoice(look: LookId): PickerChoice {
  return { selection: { kind: "fixed", look }, schemePreference: LOOKS[look].scheme };
}

/** Before mount: commits a fixed look to the store and applies it to `<html>` directly, no transition. A `null` or unrecognised id is a no-op. */
export function seedPreviewLook(look: string | null): void {
  if (look === null || !isLookId(look)) return;
  appearanceStore.getState().pick(fixedChoice(look));
  applyAppearanceToDocument(currentDocument(appearanceStore.getState()), readAppearanceEnv(window));
}

/** After mount: a real, committed switch to `look` (the same path the experience picker uses). */
export function switchPreviewLook(look: string): Promise<void> {
  if (!isLookId(look)) return Promise.reject(new Error(`previewLook: "${look}" is not a look id`));
  const current = currentDocument(appearanceStore.getState());
  return switchLook({ ...current, ...fixedChoice(look) }, { commit: true });
}
