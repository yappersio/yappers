// Applies a look named by the preview URL (`?look=`, or its `theme=` alias)
// or by a runtime `window.__HUB_PREVIEW__.setLook` call, through P1A's real
// appearance pipeline; also seeds the three other device-local seams a
// preview world can set up before mount, a mockup world's Space places, Dock
// document and push-to-talk shortcut (`seedPreviewSpaceArt`,
// `seedPreviewDock`, `seedPreviewPushToTalkKey`, near the end of this file).
//
// `seedPreviewLook` runs before the app mounts and writes straight to
// `appearanceStore`. Seeding the stored `hub.appearance.v3` alone is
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

import {
  DEFAULT_SCOPED_VOICE_KEY_BINDING,
  writeScopedVoiceShortcutPreference,
} from "../features/scopedSpaces/scopedVoiceKeyBinding";
import { applyAppearanceToDocument, readAppearanceEnv } from "../shared/theme/applyAppearance";
import { switchLook } from "../shared/theme/experienceSwitch";
import { isLookId, LOOKS, type LookId } from "../shared/theme/experiences";
import { appearanceStore, currentDocument } from "../state/appearance/appearanceStore";
import type { PickerChoice } from "../state/appearance/appearanceSchema";
import { parsePlaceRef, setSpaceArt } from "../state/appearance/spaceArtStore";
import { createDefaultUiLayout, type DockLayout } from "../state/layout/schema";
import { storageKey } from "../state/layout/storageAdapter";
import { accountStorage } from "../shared/storage/scopedStorage";

function fixedChoice(look: LookId): PickerChoice {
  return { selection: { kind: "fixed", look }, schemePreference: LOOKS[look].scheme };
}

/** Before mount: commits a fixed look to the store and applies it to `<html>` directly, no transition. A `null` or unrecognised id is a no-op. */
export function seedPreviewLook(look: string | null): void {
  if (look === null || !isLookId(look)) return;
  appearanceStore.getState().pick(fixedChoice(look));
  applyAppearanceToDocument(currentDocument(appearanceStore.getState()), readAppearanceEnv(window));
}

/**
 * Before mount: pins ambient "on" and material "glass" -- the full-quality
 * settings design-system 2.11's graphics safety check would otherwise tune
 * down to "low"/"tinted" on a launch that reports software rendering (a
 * fidelity or motion run's own `--disable-gpu`, or a headless/headed Edge
 * with no GPU driver either way). Two seams, since the check is gated by a
 * flag the document itself does not carry:
 *
 * - `firstRun` (`appearanceStore`'s own state, not the persisted document):
 *   the check runs only once per device, on a state matching a fresh
 *   profile with no stored document at all -- every fidelity or motion
 *   capture is exactly that (a brand new browser context every time), so
 *   without this the check fires on every single run. Cleared directly, the
 *   same "mutate the live singleton before mount" reasoning `seedPreviewLook`
 *   documents above (this module evaluates long after `appearanceStore`'s
 *   own module-load-time read of storage).
 * - `material`/`ambient` themselves, committed explicitly rather than left
 *   to whatever `DEFAULT_APPEARANCE` happens to hold, so this stays correct
 *   even if that default ever changes; `previewPatch`/`commitPreview` also
 *   clear `autoTuned` back to false, same as a user's own choice would, so
 *   nothing about this reads as machine-tuned in a screenshot.
 *
 * Applies to `<html>` directly for the same `gallery-*`/no-`AppearanceProvider`
 * reason `seedPreviewLook` does.
 */
export function seedPreviewFullQuality(enabled: boolean): void {
  if (!enabled) return;
  appearanceStore.setState({ firstRun: false });
  appearanceStore.getState().previewPatch({ material: "glass", ambient: "on" });
  appearanceStore.getState().commitPreview();
  applyAppearanceToDocument(currentDocument(appearanceStore.getState()), readAppearanceEnv(window));
}

/** Before mount: commits Relay's icon-only header row, as its Settings switch does. */
export function seedPreviewRelayLabelsOff(enabled: boolean): void {
  if (!enabled) return;
  appearanceStore.getState().previewPatch({ relayLabels: "off" });
  appearanceStore.getState().commitPreview();
  applyAppearanceToDocument(currentDocument(appearanceStore.getState()), readAppearanceEnv(window));
}

/** After mount: a real, committed switch to `look` (the same path the experience picker uses). */
export function switchPreviewLook(look: string): Promise<void> {
  if (!isLookId(look)) return Promise.reject(new Error(`previewLook: "${look}" is not a look id`));
  const current = currentDocument(appearanceStore.getState());
  return switchLook({ ...current, ...fixedChoice(look) }, { commit: true });
}

// Device-local Space places (design-system 11.2), the Dock document
// (design-system 9.5) and the voice push-to-talk shortcut (plan slice V9) are
// the other three seams a preview world sets up before mount, alongside the
// look above. None of the three live in `shared/theme`, so unlike
// `seedPreviewLook` none of them is read at its store's own module evaluation
// time -- see each function's own note below for what that changes about how
// it seeds.

/**
 * Before mount: writes every `spaceId -> PlaceRef` entry straight through
 * `spaceArtStore`'s own `set`, exactly the "mutate the live singleton before
 * mount" approach `seedPreviewLook` uses for `appearanceStore` above --
 * `spaceArtStore` also reads `hub.space-art.v1` once, at its own module
 * evaluation, long before a preview entry's dynamic import even starts, so a
 * plain `accountStorage` write alone would never reach an already-created
 * store. An absent or invalid place keeps the current default catalog image.
 */
export function seedPreviewSpaceArt(entries: Readonly<Record<string, unknown>>): void {
  for (const [spaceId, place] of Object.entries(entries)) {
    // The same validation as a reload: a `null` place keeps the current default.
    setSpaceArt(spaceId, parsePlaceRef(place));
  }
}

/**
 * Before mount: seeds this account's persisted Dock document (design-system
 * 9.5) straight into `hub.ui-layout.v1.<accountId>` (`storageAdapter.ts`'s
 * own key and schema). Unlike `spaceArtStore`, `uiLayoutStore` reads storage
 * lazily -- `hydrate`, called once `DesktopShell` first mounts for the
 * account, well after any preview entry runs -- so there is no live
 * singleton to mutate ahead of it; a plain, synchronous `accountStorage` write
 * here is picked up the same way a real previous session's own save would be.
 */
export function seedPreviewDock(accountId: string, dock: DockLayout): void {
  const document = createDefaultUiLayout(accountId);
  document.dock = dock;
  try {
    accountStorage.setItem(storageKey(accountId), JSON.stringify(document));
  } catch {
    // No persisted layout; DesktopShell's own mount-time reconcile still
    // builds one from the account's contacts, devices and Spaces (falling
    // back to the default, unseeded, empty Dock this function meant to avoid).
  }
}

/**
 * Before mount: persists the push-to-talk key a mockup world's own voice
 * panel names (e.g. night's own vfoot "Push to talk V ... hold to speak"),
 * as `code` (a `KeyboardEvent.code`, "KeyV" for the letter V). `null` is a
 * no-op, for the five mockups that show no bound key at all.
 *
 * `scopedVoiceBindingLabel` reads this stored binding, not the snapshot's
 * `voice.pushToTalk` flag (`scenarios.mjs`'s own field, wired separately) --
 * leaving the binding at its default (`` ` ``) would still show the wrong
 * key even with push-to-talk on. `readScopedVoiceShortcutPreference` is read
 * lazily, at account activation (`useScopedVoiceOwner.ts`'s `start`, called
 * once `DesktopShell` mounts for the account) -- like `uiLayoutStore` above,
 * well after any preview entry runs, so there is no live singleton to
 * mutate ahead of it; a plain, synchronous `accountStorage` write through the
 * module's own writer is picked up the same way a real previous session's
 * own save would be.
 */
export function seedPreviewPushToTalkKey(code: string | null): void {
  if (code === null) return;
  writeScopedVoiceShortcutPreference({
    binding: { ...DEFAULT_SCOPED_VOICE_KEY_BINDING, code },
    global: false,
  });
}
