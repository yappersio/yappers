// Maps experience ids to their pack manifests (design-system 2.6). Manifests
// are small and imported statically; their `art`, `decor` and `portals` kits
// load lazily: styles and decor before the first product render or switch,
// art and portals during optional preparation. Packs are never unloaded, so switching back
// is instant. This module, the packs themselves and the art cache keys are
// the only code that may branch on the experience (design-system 2.9).

import type { ComponentType } from "react";
import { createStore } from "zustand/vanilla";

import { isMobileRuntime } from "../platform/mobileRuntime";
import type { DecorKit } from "./decorSlots";
import { EXPERIENCE_IDS, LOOKS, type ExperienceId, type LookId } from "./experiences";
import type { ArtKit, NavLabelsState, PackPalette, PortalKit, ThemePack } from "./themePack";
import { isExperienceStyleReady, loadExperienceStyles } from "./experienceStyles";
import { EMPTY_MOBILE_KIT, mobileKitStore } from "./mobileKit";
import { PhonePreviewArt } from "./decor-defaults/PhonePreviewArt";
import { createResourceLoader } from "./resourceLoader";

/** The looks one experience has (`"sky-light" | "sky-dark"` for `"sky"`). */
export type LooksOf<E extends ExperienceId> = Extract<LookId, `${E}-${string}`>;

/** Every pack index, found by folder; each exports one `definePack` manifest. */
const packModules = import.meta.glob<Record<string, unknown>>("../experiences/*/index.ts", { eager: true });

function packFrom(module: Record<string, unknown> | undefined): ThemePack {
  const pack = Object.values(module ?? {}).find((value): value is ThemePack =>
    typeof value === "object" && value !== null && "looks" in value && "palettes" in value);
  if (pack === undefined) throw new Error("A pack folder's index.ts exports no theme pack");
  return pack;
}

const PACKS = Object.fromEntries(EXPERIENCE_IDS.map((id) => [
  id,
  packFrom(packModules[`../experiences/${id}/index.ts`]),
])) as unknown as { [E in ExperienceId]: ThemePack<LooksOf<E>> };

export function getThemePack<E extends ExperienceId>(id: E): ThemePack<LooksOf<E>> {
  return PACKS[id];
}

/** The pack of the look's experience, seen through that one look. */
function packOfLook(look: LookId): ThemePack<LookId> {
  // Each pack declares its own looks; indexing it by one of them is sound.
  return PACKS[LOOKS[look].experience] as unknown as ThemePack<LookId>;
}

export function packPalette(look: LookId): PackPalette {
  return packOfLook(look).palettes[look];
}

/** The eager picker miniature of the look's pack (design-system 11.9), as a window or a phone. */
export function previewArtFor(look: LookId, form: "window" | "phone" = "window"): ComponentType<{ look: LookId }> {
  const pack = packOfLook(look);
  return form === "window" ? pack.previewArt : pack.phonePreviewArt ?? PhonePreviewArt;
}

export function appearanceSettingsFor(look: LookId): ComponentType | undefined {
  return packOfLook(look).appearanceSettings;
}

export function appearanceSettingsPlacementFor(look: LookId): "group" | "rendering" {
  return packOfLook(look).appearanceSettingsPlacement ?? "group";
}

/** Every pack's Appearance preview, in pack order; only packs with such a setting have one. */
const appearancePreviews = Object.values(PACKS).flatMap(
  (pack) => (pack.appearancePreview === undefined ? [] : [pack.appearancePreview]),
);

/** The shared Appearance bar follows every pack's pending setting preview. */
export function subscribeAppearancePreviews(listener: () => void): () => void {
  const cleanups = appearancePreviews.map((preview) => preview.subscribe(listener));
  return () => cleanups.forEach((cleanup) => cleanup());
}

export function appearancePreviewsPending(): boolean {
  return appearancePreviews.some((preview) => preview.isPending());
}

/** Keep every pack setting the Appearance bar previewed. */
export function commitAppearancePreviews(): void {
  for (const preview of appearancePreviews) preview.commit();
}

/** Cancel every pack setting the Appearance bar previewed. */
export function rollbackAppearancePreviews(): void {
  for (const preview of appearancePreviews) preview.rollback();
}

/** Start every pack setting over at its default, as Reset Appearance does. */
export function resetAppearancePreviews(): void {
  for (const preview of appearancePreviews) preview.reset();
}

/** Packs without their own label setting keep the dock icon-only; the owner chose icons with
 * label tooltips (2026-12-01). Relay ships its own switch. */
const DEFAULT_NAV_LABELS = createStore<NavLabelsState>()(() => ({ value: "off" }));

export function navLabelsStoreFor(experience: ExperienceId) {
  return PACKS[experience].navLabels ?? DEFAULT_NAV_LABELS;
}

/** Latin and Latin Extended text, so both subsets of a face load (dotted capital I, s-cedilla). */
export const FONT_SAMPLE = "Hub \u0130\u015f\u011f";

export function packFonts(id: ExperienceId): readonly string[] {
  const fonts = PACKS[id].fonts;
  return isMobileRuntime() ? [...fonts, '400 16px "Inter"', '600 16px "Inter"'] : fonts;
}

export interface PackKitsState {
  art: Partial<Record<ExperienceId, ArtKit>>;
  decor: Partial<Record<ExperienceId, DecorKit>>;
  portals: Partial<Record<ExperienceId, PortalKit>>;
}

/** The kits loaded so far; decor slots re-render when a kit arrives. */
export const packKitsStore = createStore<PackKitsState>()(() => ({
  art: {},
  decor: {},
  portals: {},
}));

export interface LoadedPackKits {
  art: ArtKit;
  decor: DecorKit;
  portals: PortalKit;
}

const loading = new Map<ExperienceId, Promise<LoadedPackKits>>();

const decorLoading = createResourceLoader(async (id: ExperienceId) => {
  const decor = await PACKS[id].decor();
  packKitsStore.setState((state) => ({ decor: { ...state.decor, [id]: decor } }));
  return decor;
});

// The phone's kit: only the mobile runtime fetches it, so no desktop graph holds it.
const mobileLoading = createResourceLoader(async (id: ExperienceId) => {
  const kit = (await PACKS[id].mobile?.()) ?? EMPTY_MOBILE_KIT;
  mobileKitStore.setState((state) => ({ kits: { ...state.kits, [id]: kit } }));
  return kit;
});

/** Layout components and styles (and on a phone, the mobile kit) must be ready before a look becomes visible. */
export function loadPackEssentials(id: ExperienceId): Promise<void> {
  const mobile = isMobileRuntime() ? [mobileLoading.ensure(id)] : [];
  const fallback = PACKS[id].portalFallback ? [loadPackKits(id)] : [];
  return Promise.all([loadExperienceStyles(id), decorLoading.ensure(id), ...mobile, ...fallback])
    .then(() => undefined);
}

export function isPackEssentialsReady(id: ExperienceId): boolean {
  return isExperienceStyleReady(id) && decorLoading.isReady(id) &&
    (!PACKS[id].portalFallback || !!packKitsStore.getState().portals[id]) &&
    (!isMobileRuntime() || mobileLoading.isReady(id));
}

/**
 * Loads the three lazy kits of a pack once; later calls share the first
 * promise. A failed load is forgotten so the next switch retries it.
 */
export function loadPackKits(id: ExperienceId): Promise<LoadedPackKits> {
  const pending = loading.get(id);
  if (pending !== undefined) return pending;
  const pack = PACKS[id];
  const promise = Promise.all([pack.art(), decorLoading.ensure(id), pack.portals()]).then(
    ([art, decor, portals]) => {
      packKitsStore.setState((state) => ({
        art: { ...state.art, [id]: art },
        decor: { ...state.decor, [id]: decor },
        portals: { ...state.portals, [id]: portals },
      }));
      return { art, decor, portals };
    },
  );
  void promise.catch(() => {
    if (loading.get(id) === promise) loading.delete(id);
  });
  loading.set(id, promise);
  return promise;
}
