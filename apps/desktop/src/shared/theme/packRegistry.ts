// Maps experience ids to their pack manifests (design-system 2.6). Manifests
// are small and imported statically; their `art`, `decor` and `portals` kits
// load lazily: styles and decor before the first product render or switch,
// art and portals during optional preparation. Packs are never unloaded, so switching back
// is instant. This module, the packs themselves and the art cache keys are
// the only code that may branch on the experience (design-system 2.9).

import type { ComponentType } from "react";
import { createStore } from "zustand/vanilla";

import { horizonPack } from "../experiences/horizon";
import { lensPack } from "../experiences/lens";
import { nightPack } from "../experiences/night";
import { pixelPack } from "../experiences/pixel";
import { relayPack } from "../experiences/relay";
import { skyPack } from "../experiences/sky";
import { terminalPack } from "../experiences/terminal";
import { isMobileRuntime } from "../platform/mobileRuntime";
import type { DecorKit } from "./decorSlots";
import { LOOKS, type ExperienceId, type LookId } from "./experiences";
import type { ArtKit, PackPalette, PortalKit, ThemePack } from "./themePack";
import { isExperienceStyleReady, loadExperienceStyles } from "./experienceStyles";
import { EMPTY_MOBILE_KIT, mobileKitStore } from "./mobileKit";
import { PhonePreviewArt } from "./decor-defaults/PhonePreviewArt";
import { createResourceLoader } from "./resourceLoader";

/** The looks one experience has (`"sky-light" | "sky-dark"` for `"sky"`). */
export type LooksOf<E extends ExperienceId> = Extract<LookId, `${E}-${string}`>;

const PACKS: { [E in ExperienceId]: ThemePack<LooksOf<E>> } = {
  sky: skyPack,
  night: nightPack,
  lens: lensPack,
  horizon: horizonPack,
  pixel: pixelPack,
  relay: relayPack,
  terminal: terminalPack,
};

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

const BAHNSCHRIFT = '600 16px "Hub Bahnschrift"';

/**
 * The faces an experience's display, label, brand and mono roles use
 * (design-system 3.6), awaited before its first render and during a switch
 * so no title reflows: the bundled Monda and Fira Code, and the local
 * "Hub Bahnschrift" face (shared/fonts/fonts.css). Segoe UI never swaps.
 */
const PACK_FONTS: Record<ExperienceId, readonly string[]> = {
  sky: [BAHNSCHRIFT, '700 16px "Monda"', '400 16px "Fira Code"'],
  night: [BAHNSCHRIFT, '700 16px "Monda"', '400 16px "Fira Code"'],
  lens: [BAHNSCHRIFT, '400 16px "Fira Code"'],
  horizon: [BAHNSCHRIFT, '700 16px "Monda"', '400 16px "Fira Code"'],
  pixel: [BAHNSCHRIFT, '700 16px "Monda"', '400 16px "Fira Code"'],
  relay: [BAHNSCHRIFT, '400 16px "Fira Code"', '500 16px "Fira Code"'],
  terminal: ['400 24px "Threshold Grid"'],
};

/** Latin and Latin Extended text, so both subsets of a face load (dotted capital I, s-cedilla). */
export const FONT_SAMPLE = "Hub \u0130\u015f\u011f";

export function packFonts(id: ExperienceId): readonly string[] {
  return isMobileRuntime() ? [...PACK_FONTS[id], '400 16px "Inter"', '600 16px "Inter"'] : PACK_FONTS[id];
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
