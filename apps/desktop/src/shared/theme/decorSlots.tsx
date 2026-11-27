// Decor slots (design-system 2.7): named places where each experience renders
// its own component. Features render slots through `useDecor`; they never
// import a pack. Defaults are registered, not imported: P1A registers the
// component-level defaults below, P2A the shell-level ones from its own
// module scope, so `shared/` never imports from `app/`.
//
// The props of the shell-level slots carry payload types P2A owns; they are
// declared here as empty interfaces that P2A completes by declaration
// merging (`declare module ".../shared/theme/decorSlots"`).

import type { ComponentType, ReactElement, ReactNode, RefObject, SVGProps } from "react";
import { useStore } from "zustand";

import type { DeviceSnapshot } from "../../bridge/backend";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { PlaceRef } from "../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "./applyAppearance";
import { ArrivalEffect } from "./decor-defaults/ArrivalEffect";
import { ChannelStart } from "./decor-defaults/ChannelStart";
import { DeliveryTickArt } from "./decor-defaults/DeliveryTickArt";
import { EmptyArt } from "./decor-defaults/EmptyArt";
import { Frame } from "./decor-defaults/Frame";
import { SpeakingRing } from "./decor-defaults/SpeakingRing";
import { Texture } from "./decor-defaults/Texture";
import { Wordmark } from "./decor-defaults/Wordmark";
import type { LookId } from "./experiences";
import type { LinkMapSelf } from "./linkMapLayout";
import { packKitsStore, previewArtFor } from "./packRegistry";

// ---------------------------------------------------------------------------
// Link maps (Voice context, a Space's Peers panel, Home, Devices).

export type LinkPath = "direct" | "relayed" | "connecting";
export type DeviceState = DeviceSnapshot["status"];

/**
 * `path`: how this device reaches the node; none for a peer that is here
 * without a link to this device, and for a device on a map that knows no path
 * (Home, Devices). `state`: a device's state; a peer that just left the Space
 * is held in place as `inactive` (`usePeerLinkMap`). `detail`: the member
 * panel's own words for the link's round trip ("37 ms"), which a style says to
 * assistive technology.
 */
export interface LinkNode {
  id: string;
  kind: "self" | "peer" | "device" | "server";
  label: string;
  path?: LinkPath;
  state?: DeviceState;
  speaking?: boolean;
  detail?: string;
}

/**
 * `path`: the transport path the link reports, or `null` where none is known
 * (a device link: devices carry no path telemetry), which every pack draws
 * as a neutral, static line (`data-path="unknown"`) and counts in no legend.
 * `live`: backed by a voice link in the connected state; only live edges may
 * pulse.
 */
export interface LinkEdge {
  from: string;
  to: string;
  path: LinkPath | null;
  live: boolean;
  /** A held physical connection, without enabling voice/decor pulses. */
  connected?: boolean;
}

// ---------------------------------------------------------------------------
// Payloads of the component-level slots.

/** The kinds of empty-state art (design-system 11.8). */
export type EmptyArtKind =
  | "no-spaces"
  | "no-channels"
  | "pick-space"
  | "no-messages-dm"
  | "voice-empty"
  | "blank-canvas"
  | "no-friends"
  | "no-requests"
  | "no-ignored"
  | "no-blocked"
  | "no-results"
  | "no-activity"
  | "nothing-needs-you"
  | "history-pending"
  | "only-this-device"
  | "offline"
  | "error"
  | "not-found";

export type DeliveryTickState = "sending" | "queued" | "sent" | "delivered" | "failed" | "degraded";
/**
 * A texture's payload. `barcode` is a seeded, decorative barcode (the same
 * seed always draws the same bars) of `width` x `height` CSS px; packs
 * without one render nothing.
 */
export type TextureProps =
  | { kind: "scanlines" | "grain" | "dither" }
  | { kind: "barcode"; seed: string; width: number; height: number };
export type FrameElement = "div" | "section" | "article" | "li" | "span";

export interface SpeakingRingProps {
  /** Avatar size in CSS px. */
  size: number;
  speaking: boolean;
  /** True on the voice stage (the larger ring and gap). */
  stage: boolean;
}

export interface FrameProps {
  as: FrameElement;
  children: ReactNode;
}

export interface ChannelStartProps {
  channel: { id: string; name: string };
  space: { id: string; name: string };
  place: PlaceRef;
}

// ---------------------------------------------------------------------------
// Payloads of the shell-level slots, completed by P2A.

export interface ShellLayoutProps {}
export interface WorldBackdropProps {}
export interface SpaceSwitcherProps {}
export interface SpacePeekProps {}
export interface SpaceHeaderProps {}
export interface OnboardingStageProps {}
export interface HomeHeroProps {}
export interface ContextCardProps {}

export interface DecorSlotProps {
  ShaderLayer: { shell: RefObject<HTMLElement | null>; routeKey: string };
  ShellLayout: ShellLayoutProps;
  WorldBackdrop: WorldBackdropProps;
  SpaceSwitcher: SpaceSwitcherProps;
  SpacePeek: SpacePeekProps;
  SpaceHeader: SpaceHeaderProps;
  SpaceMarks: { accountId: string; ids: readonly string[]; children: ReactNode };
  SpaceMark: { spaceId: string; children?: ReactNode };
  ChannelListDecor: { accent: string };
  ChannelTypeIcon: {
    kind: "text" | "voice" | "announcement" | "private" | "app";
    children: ReactElement<SVGProps<SVGSVGElement>>;
  };
  /** `layout`: the self node at the centre (Home, Devices; the default) or on the ring (voice). */
  LinkMap: { nodes: LinkNode[]; edges: LinkEdge[]; focusId?: string; layout?: LinkMapSelf };
  VoiceStageDecor: { place: PlaceRef; participantsCount: number };
  SpeakingRing: SpeakingRingProps;
  Frame: FrameProps;
  Texture: TextureProps;
  ArrivalEffect: { targetRef: RefObject<HTMLElement | null> };
  DeliveryTickArt: { state: DeliveryTickState };
  ChannelStart: ChannelStartProps;
  Wordmark: { size: "sm" | "md" | "lg" };
  EmptyArt: { kind: EmptyArtKind; size: "inline" | "panel" | "page" };
  /** The static geometry under the Activity header's traffic pulses. */
  TrafficArt: Record<string, never>;
  /** The static geometry of the network loader's motif. */
  LoaderArt: Record<string, never>;
  /** A pack's provider for the buildings its Space switcher draws. */
  SpaceBuildingsProvider: {
    accountId: string;
    spaces: readonly ScopedSpaceSummary[];
    children: ReactNode;
  };
  OnboardingStage: OnboardingStageProps;
  HomeHero: HomeHeroProps;
  ContextCard: ContextCardProps;
  /** `form`: a desktop window (the default) or a phone. */
  PreviewArt: { look: LookId; form?: "window" | "phone" };
}

export type DecorSlotName = keyof DecorSlotProps;

/** A pack's decor kit: a missing slot keeps the default. */
export type DecorKit = { [K in DecorSlotName]?: ComponentType<DecorSlotProps[K]> };

// ---------------------------------------------------------------------------
// Registration and resolution.

const defaults: DecorKit = {};

/** Registers the default renderer of a slot; the last registration wins. */
export function registerDefaultDecor<K extends DecorSlotName>(
  slot: K,
  component: ComponentType<DecorSlotProps[K]>,
): void {
  (defaults as Record<K, ComponentType<DecorSlotProps[K]>>)[slot] = component;
}

function NullDecor(): null {
  return null;
}

/** Picker cards preview other experiences, so this slot dispatches on its `look` prop. */
function PreviewArtSlot({ look, form }: { look: LookId; form?: "window" | "phone" }) {
  const Art = previewArtFor(look, form);
  return <Art look={look} />;
}

/**
 * The renderer of `slot` in the applied experience: the pack's component once
 * its decor kit has loaded, else the registered default, else nothing.
 */
export function useOptionalDecor<K extends DecorSlotName>(slot: K) {
  const experience = useStore(appliedAppearanceStore, (state) => state.effective.experience);
  const packComponent = useStore(packKitsStore, (state) => state.decor[experience]?.[slot]);
  if (slot === "PreviewArt") {
    return PreviewArtSlot as ComponentType<DecorSlotProps[K]>;
  }
  return (packComponent ?? defaults[slot] ?? null) as ComponentType<DecorSlotProps[K]> | null;
}

export function useDecor<K extends DecorSlotName>(slot: K): ComponentType<DecorSlotProps[K]> {
  return useOptionalDecor(slot) ?? NullDecor;
}

registerDefaultDecor("SpeakingRing", SpeakingRing);
registerDefaultDecor("Frame", Frame);
registerDefaultDecor("Texture", Texture);
registerDefaultDecor("ArrivalEffect", ArrivalEffect);
registerDefaultDecor("DeliveryTickArt", DeliveryTickArt);
registerDefaultDecor("ChannelStart", ChannelStart);
registerDefaultDecor("Wordmark", Wordmark);
registerDefaultDecor("EmptyArt", EmptyArt);

registerDefaultDecor("SpaceMark", ({ children }) => <>{children}</>);

registerDefaultDecor("SpaceMarks", ({ children }) => <>{children}</>);

registerDefaultDecor("SpaceBuildingsProvider", ({ children }) => <>{children}</>);

registerDefaultDecor("ChannelTypeIcon", ({ children }) => children);
