// The phone's kit per experience (mobile overhaul, foundation): what a pack adds to the one mobile
// shell, loaded lazily for the applied look only and only in the mobile runtime (packRegistry's
// `loadPackEssentials`), so neither desktop nor another look ever fetches it. Every field is
// optional; a missing one keeps the generic mobile UI, so looks migrate one at a time.
//
// - `slots`: art the shell renders in fixed places (the app bar's band, the tab bar's bed, marker
//   and glyphs, a dock item, a backdrop crop, the Home hero, the voice stage, the profile banner).
// - `motion`: route push and pop, the tab change, the sheet entry and the release spring. Keyframes
//   may only animate transform and opacity; reduced motion skips them.
// - `spaceSwitch`: a short (400 to 600 ms) switch played over the shell; the route changes at
//   `coverAt`. Runs only when the destination's channel list is cached.
// - `fonts`: custom properties naming font stacks, set on the root while the kit is applied (a
//   phone lacks Windows' faces, so a pack puts its bundled face first).
// - `haptics`: the native feedback kind per gesture.

import type { ComponentType, ReactNode } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import type { SwitcherSpaceItem } from "../../app/shell/switcherModel";
import type { PlaceRef } from "../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "./applyAppearance";
import type { ExperienceId } from "./experiences";
import type { SpringConfig } from "./themePack";

/** The four tabs of the phone's bottom bar. */
export type MobileDestination = "home" | "messages" | "spaces" | "activity";

export interface MobileSlotProps {
  MobileModeToggleArt: { mode: "spaces" | "lite" };
  /** A band behind the app bar's content; drawn under its title and buttons. */
  MobileHeaderArt: { place: PlaceRef; surface: "place" | "system" };
  /** The tab bar's bed, behind its stops. `index` is the current tab (0 to `count` - 1). */
  MobileTabBed: { index: number; count: number };
  /** The current tab's marker; the shell positions it on the current stop. */
  MobileTabMarker: { index: number; count: number };
  /** One tab's glyph, 24 to 30 px. */
  MobileTabGlyph: { id: MobileDestination };
  /** A Space in the drawer's dock (pack-sized) or a compact summary; badges are the shell's. */
  MobileDockItem: { item: SwitcherSpaceItem; current: boolean; index?: number };
  /** A still crop of a place behind a screen's content, baked once per place and size. */
  MobileBackdrop: { place: PlaceRef };
  /** Home's top band around the greeting (`children`). */
  MobileHomeHero: { place: PlaceRef; children: ReactNode };
  /** The floor under a voice room's tiles. */
  MobileVoiceStage: { place: PlaceRef; participants: number };
  /** A profile's banner art, in place of the generic scene. */
  MobileProfileBanner: { place: PlaceRef };
}

export type MobileSlotName = keyof MobileSlotProps;
export type MobileSlots = { [K in MobileSlotName]?: ComponentType<MobileSlotProps[K]> };

export interface MobileMotion {
  /** A page pushed over the stage, and the stage coming back on pop. */
  push: Keyframe[];
  pop: Keyframe[];
  /** A tab's tree shown in place of another. */
  tab: Keyframe[];
  /** A bottom sheet's entry; without it the sheet keeps the shell's CSS entry. */
  sheet?: Keyframe[];
  /** Durations (ms) of the route, tab and sheet keyframes. */
  durations: { route: number; tab: number; sheet: number };
  easing: string;
  /** Drawers and sheets settling after a release. */
  spring: SpringConfig;
}

export interface MobileSpaceSwitchContext {
  /** A fixed, empty layer over the whole shell; the switch draws into it and leaves it. */
  layer: HTMLElement;
  to: { spaceId: string; label: string; place: PlaceRef };
  /** The pressed control (a dock item), if any. */
  origin: DOMRect | null;
  /** Settles once the destination has replaced the stage (after `coverAt`); reveal after it. */
  arrived: Promise<void>;
}

export interface MobileSpaceSwitch {
  /** When (ms after start) the destination may replace the stage under the cover. */
  coverAt: number;
  /** Settles when the switch has finished; its layer is removed then. */
  done: Promise<void>;
}

export type MobileHapticKind = "longPress" | "send" | "toggle" | "error";

export interface MobileKit {
  slots?: MobileSlots;
  /** A pack may carry its still world through every route, under its reading surfaces. */
  backdrop?: "stage";
  motion?: Partial<MobileMotion>;
  spaceSwitch?: (ctx: MobileSpaceSwitchContext) => MobileSpaceSwitch;
  fonts?: Readonly<Record<`--${string}`, string>>;
  haptics?: Partial<Record<"tab" | "switch", MobileHapticKind>>;
}

/** Today's generic mobile motion: the push slide, the pop parallax, the tab settle. */
export const DEFAULT_MOBILE_MOTION: MobileMotion = {
  push: [{ transform: "translate3d(100%,0,0)" }, { transform: "translate3d(0,0,0)" }],
  pop: [{ transform: "translate3d(-20%,0,0)" }, { transform: "translate3d(0,0,0)" }],
  tab: [{ opacity: 0.92 }, { opacity: 1 }],
  durations: { route: 260, tab: 260, sheet: 260 },
  easing: "cubic-bezier(.2,.8,.2,1)",
  spring: { stiffness: 480, damping: 42, mass: 0.8 },
};

export const EMPTY_MOBILE_KIT: MobileKit = {};

/** The kits loaded so far, per experience; filled by packRegistry. */
export const mobileKitStore = createStore<{ kits: Partial<Record<ExperienceId, MobileKit>> }>()(() => ({
  kits: {},
}));

/** The applied experience's kit (empty until it loads). */
export function activeMobileKit(): MobileKit {
  const experience = appliedAppearanceStore.getState().effective.experience;
  return mobileKitStore.getState().kits[experience] ?? EMPTY_MOBILE_KIT;
}

export function useMobileKit(): MobileKit {
  const experience = useStore(appliedAppearanceStore, (state) => state.effective.experience);
  return useStore(mobileKitStore, (state) => state.kits[experience]) ?? EMPTY_MOBILE_KIT;
}

/** The applied kit's renderer of `slot`, or null where the generic UI renders. */
export function useMobileSlot<K extends MobileSlotName>(slot: K): ComponentType<MobileSlotProps[K]> | null {
  const kit = useMobileKit();
  return (kit.slots?.[slot] as ComponentType<MobileSlotProps[K]> | undefined) ?? null;
}

/** The applied kit's motion, completed by the generic presets. */
export function activeMobileMotion(): MobileMotion {
  const motion = activeMobileKit().motion;
  return motion === undefined ? DEFAULT_MOBILE_MOTION : { ...DEFAULT_MOBILE_MOTION, ...motion };
}

const MOTION_PROPERTIES = new Set(["transform", "opacity", "offset", "easing", "composite"]);

/** Whether keyframes animate only transform and opacity. Masks and clips must stay static. */
export function compositorOnly(keyframes: readonly Keyframe[]): boolean {
  return keyframes.every((frame) => Object.keys(frame).every((key) => MOTION_PROPERTIES.has(key)));
}
