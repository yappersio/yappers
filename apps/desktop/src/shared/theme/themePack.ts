// The theme pack contract (design-system 2.6). A pack (`shared/experiences/<id>/`)
// exports one manifest built with `definePack`; heavy parts are lazy kits.
// Until a pack ships its own kits, the defaults below render neutral
// versions of everything, so no screen waits on art.
//
// The two-phase portal contract of design-system 5.3.1 is declared here
// because every pack's `PortalKit` names it; the portal engine (P1D,
// `shared/ui/portal/`) implements it and re-exports these types. Services
// owned by later packages are declared as empty interfaces that their
// owners complete by declaration merging from their own modules:
// `EffectsWorker` (5.3.5) and `TextureCache` (5.3.4), both P1D.

import type { ComponentType, ReactNode } from "react";
import type { StoreApi } from "zustand/vanilla";

import type { MessageCatalog } from "../../i18n/types";
import type { TerminalColors } from "../../state/appearance/terminalColors";
import type { PlaceRef } from "../../state/appearance/spaceArtStore";
import type { DecorKit, EmptyArtKind } from "./decorSlots";
import type { MobileKit } from "./mobileKit";
import type { ExperienceId, LookId } from "./experiences";
import type { PackLook } from "./packMeta";

/** The one effects worker's client (5.3.5); completed by P1D. */
export interface EffectsWorker {}
/** The bitmap texture cache (5.3.4); completed by P1D. */
export interface TextureCache {}

export interface SpringConfig {
  stiffness: number;
  damping: number;
  mass: number;
}

export interface MotionProfile {
  springs: { snappy: SpringConfig; standard: SpringConfig; gentle: SpringConfig };
  /** Pixel City: hover and press in 2 steps, entrances in 4; null elsewhere. */
  quantize: null | { hover: number; enter: number };
  press: { scale: number; shift: number };
}

/** Gradient stops and the initials colour of one person colour. */
export interface PersonPalette {
  a: string;
  b: string;
  ink: string;
}

export interface PackPalette {
  spaceAccents: readonly string[];
  people: readonly PersonPalette[];
}

/** Pure generators returning SVG strings (section 11). */
export interface ArtKit {
  avatarMode?: "image" | "mask";
  renderAvatar(seed: string, initials: string, look: LookId, px: number): string;
  renderEmpty(kind: EmptyArtKind, look: LookId, size: "inline" | "panel" | "page"): string;
}

// ---------------------------------------------------------------------------
// The two-phase portal contract (design-system 5.3.1).

export type PortalKind = "space" | "space-quick" | "peer" | "handoff";

/** Only facts the backend reported. */
export interface PortalFacts {
  members?: number;
  channels?: number;
}

export interface PortalRequest {
  kind: PortalKind;
  from: { place: PlaceRef; label: string; code?: string; origin?: DOMRect; facts?: PortalFacts };
  to: { place: PlaceRef; label: string; code?: string; target?: DOMRect; facts?: PortalFacts };
  /** The route change, inside `startTransition`; called by the engine when `cover()` resolves. */
  navigate: () => void;
  /** Matched by `usePortalArrival()` in the destination route. */
  arrivalKey: string;
}

export interface PreparedPortal {
  /** Optional interruption signal; the engine settles without replaying a cancelled cover. */
  cancelled?: Promise<void>;
  /** Phase A with one start time; resolves at `coverAt` and holds its cover. */
  cover(): Promise<void>;
  /** Phase B with one new start time; resolves at its last frame. */
  reveal(): Promise<void>;
  /** Releases layers and uncached textures. */
  dispose(): void;
}

export interface PortalDirector {
  /** End of phase B at nominal arrival. */
  readonly duration: number;
  /** The old content is invisible from here on. */
  readonly coverAt: number;
  /** Phase B's nominal start. */
  readonly revealAt: number;
  prepare(req: PortalRequest, ctx: PortalContext): Promise<PreparedPortal>;
}

/** Region parts share keyframes and a transform origin at the rect's centre. */
export interface RegionTarget {
  parts: HTMLElement[];
  rect: DOMRect;
}

/** The world's A/B slots behind the shell (design-system 5.6, implemented by P2A). */
export interface WorldHandle {
  slotA(): HTMLElement;
  slotB(): HTMLElement;
  swap(): void;
  /** After director disposal, releases only the exact retired back slot's owned pixels. */
  clearSpare?(retired?: HTMLElement): void;
  pause(): void;
  resume(): void;
  bitmap(): ImageBitmap | null;
}

export interface PortalViewport {
  w: number;
  h: number;
  dpr: number;
}

export interface PortalContext {
  root: HTMLElement;
  world: WorldHandle;
  regions: { nav: RegionTarget; stage: RegionTarget; context: RegionTarget; chrome: HTMLElement };
  worker: EffectsWorker;
  textures: TextureCache;
  look: LookId;
  reducedMotion: boolean;
  viewport: PortalViewport;
}

// ---------------------------------------------------------------------------
// The experience switch accent (design-system 2.10). A pack authors one
// accent to the 560 ms budget of 2.10; it plays only inside the picker card
// that was chosen, where SwitchAccentHost time-compresses it (through each
// animation's playbackRate) to CARD_ACCENT_MS, 180 ms. The whole-app switch
// itself is a plain crossfade (experienceSwitch.ts).

export interface SwitchAccentContext {
  root: HTMLElement;
  look: LookId;
  viewport: PortalViewport;
  worker: EffectsWorker;
  textures: TextureCache;
}

export interface SwitchAccent {
  /** Mounted in the card's accent box, absolutely positioned and clipped by it. */
  element: HTMLElement;
  /** Transform and opacity only, on children of `element`, created paused; ends by 560 ms. */
  play(): Animation[];
  /** Called exactly once by the caller. */
  dispose(): void;
}

export interface PortalKit {
  fallbackPortal?: PortalDirector;
  peerPortal?: PortalDirector;
  spacePortal: PortalDirector;
  quickPortal: PortalDirector;
  handoff: PortalDirector;
  peerAccent(clone: HTMLElement, ctx: PortalContext): Animation[];
  switchAccent(ctx: SwitchAccentContext): Promise<SwitchAccent>;
}

// ---------------------------------------------------------------------------
// Small layout traits and pack-owned pieces of the shared surfaces.

export interface BrandMarkProps {
  size?: number;
  mode?: "brand" | "typing";
  typing?: boolean;
}

/** How a pack prints the member panel's header and group counts (design-system 10.4). */
export interface MemberPanelTrait {
  kind: "members" | "peers";
  grouping: "presence" | "path";
  /** Open Sky lists who is here and keeps the rest behind "Show all". */
  collapsible: boolean;
  action: "invite" | "find" | "close" | "none";
  foot: "offline" | "facts" | "mesh" | "shelf" | "service" | "none";
  metrics: { row: number; head: number; gap: number; avatar: number };
  count: "online-of" | "total" | "online-of-total" | "members" | "padded-caps";
  /** Aperture heads its online group "Here now" and its offline one "Away". */
  onlineHead?: "here-now";
  offlineHead?: "away";
  /** Relay prints a Space kicker above the title and a waiting note above the rows. */
  kicker?: boolean;
  waitingNote?: boolean;
  /** Relay prints counts as 02/07. */
  paddedCounts?: boolean;
}

/** Everything a pack's Space-menu contribution needs from the shared menu. */
export interface SpaceMenuContext {
  accountId: string;
  spaceId: string;
  spaceName: string;
  /** The pack entry the reader opened, or null. */
  activeItem: string | null;
  openItem(id: string): void;
  closeItem(): void;
}

export interface SpaceMenuItem {
  id: string;
  label: string;
  icon: ReactNode;
  /** A promise keeps the row busy until it settles. */
  onSelect(): void | Promise<void>;
}

/** The entries a pack adds to a Space's shared menu, and the dialog they open. */
export interface SpaceMenuKit {
  items(context: SpaceMenuContext, messages: MessageCatalog): readonly SpaceMenuItem[];
  overlay(context: SpaceMenuContext, messages: MessageCatalog): ReactNode;
}

/** A pack-owned on/off preference that the shared header reads. */
export interface NavLabelsState {
  value: "on" | "off";
}

/**
 * A pack-owned Appearance setting that uses the shared Keep/Cancel bar: its
 * switch shows a preview, Keep persists it and Cancel restores the committed
 * value. The settings page subscribes to every manifest's preview, so a
 * pending pack change keeps the bar on screen even after a look switch.
 */
export interface AppearancePreview {
  /** Notifies while `isPending` changes. */
  subscribe(listener: () => void): () => void;
  /** True while a value is shown but not yet persisted. */
  isPending(): boolean;
  /** Persists the previewed value; a no-op when nothing is pending. */
  commit(): void;
  /** Drops the previewed value and shows the committed one; a no-op when nothing is pending. */
  rollback(): void;
  /** Restores the setting's default and persists it, as Reset Appearance does. */
  reset(): void;
}

// ---------------------------------------------------------------------------
// The manifest.

export interface ThemePack<L extends LookId = LookId> {
  id: ExperienceId;
  looks: readonly PackLook<L>[];
  /** The faces the pack's roles load before its first visible frame (design-system 3.6). */
  fonts: readonly string[];
  palettes: Record<L, PackPalette>;
  motion: MotionProfile;
  art: () => Promise<ArtKit>;
  decor: () => Promise<DecorKit>;
  portals: () => Promise<PortalKit>;
  /** Load the kit for its optional reduced-motion/portals-off director. */
  portalFallback?: boolean;
  /** The picker miniature: eager, inline SVG of at most 150 nodes coloured by tokens (11.9). */
  previewArt: ComponentType<{ look: L }>;
  /**
   * The picker miniature on a phone: the phone shell in small, eager like `previewArt`; without
   * one the picker draws the shared phone miniature in the look's colours.
   */
  phonePreviewArt?: ComponentType<{ look: L }>;
  /** Optional optical mark; the shared brand consumer keeps its behavior in other packs. */
  brandMark?: ComponentType<BrandMarkProps>;
  /** Optional look-owned controls inside the shared Appearance page. */
  appearanceSettings?: ComponentType;
  /**
   * Where the pack's Appearance controls render: its own group before the backdrop (the default),
   * or a row at the end of the shared Rendering group.
   */
  appearanceSettingsPlacement?: "group" | "rendering";
  /** A pack-owned header-label preference, read by the shared navigation. */
  navLabels?: StoreApi<NavLabelsState>;
  /** A pack-owned Appearance setting that joins the shared Keep/Cancel preview. */
  appearancePreview?: AppearancePreview;
  /** The phone's kit (shared/theme/mobileKit.ts): lazy, loaded only in the mobile runtime. */
  mobile?: () => Promise<MobileKit>;
  /**
   * What the context column shows beside a voice channel's stage, as the
   * experience's concept does (design-system 10.3): the voice session
   * (`"session"`, the default), the Space's own column (`"space"`), or no
   * column (`"none"`). Read through `useVoiceContextMode`.
   */
  voiceContext?: VoiceContextMode;
  /** Keep all dock names, then all icons, before nav labels when they fit beside an icon nav. */
  headerDockPriority?: "names";
  /** Compact footers keep screen share among the existing call keys. */
  voiceSharePlacement?: "controls";
  /** The member panel's dialect and row geometry. */
  memberPanel: MemberPanelTrait;
  /** The Space menu entries and dialog this pack contributes. */
  spaceMenu?: SpaceMenuKit;
  /** The primary navigation is a vertical rail rather than a horizontal row. */
  navOrientation?: "vertical";
  /** A private channel keeps its "#" and puts the lock at the row's end. */
  lockAtEnd?: boolean;
  /**
   * The bubble corner's largest radius: a number for a cut corner, `null` for square corners,
   * and absent for the shared rounded maximum.
   */
  bubbleRadiusMax?: number | null;
  /** Attachment rows draw the look's barcode beside their name. */
  attachmentRowTools?: boolean;
  /** Portals own the world's A/B slots and must prepare them before a switch. */
  ownsWorldSlots?: boolean;
  /** The pack's art is drawn on whole device pixels (Pixel City). */
  integerScaleArt?: boolean;
  /** How many slots the Activity traffic motif has; three when absent. */
  activityTrafficSlots?: number;
  /** A profile without a usable banner seeds from the shared dark abstracts. */
  profileBannerSource?: "shared-dark";
  /** Onboarding shows the look's own default place instead of a city. */
  onboardingPlace?: "own-default";
  /** Optional device-colour surfaces used to keep role names readable. */
  roleSurfaces?(colors: TerminalColors): readonly string[];
}

/** See `ThemePack.voiceContext`. */
export type VoiceContextMode = "session" | "space" | "none";

/** Declares a pack; infers its looks from `looks`. */
export function definePack<L extends LookId>(pack: ThemePack<L>): ThemePack<L> {
  return pack;
}

// ---------------------------------------------------------------------------
// Default kits: neutral, token-coloured, no raw colours and no motion.

function blankSvg(w: number, h: number): string {
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}"></svg>`;
}

const EMPTY_ART_PX = { inline: 48, panel: 96, page: 200 } as const;

/** Transparent art: the surface behind it (`--hub-bg-window` or a fill) shows through. */
export const DEFAULT_ART_KIT: ArtKit = {
  renderAvatar: (_seed, _initials, _look, px) => blankSvg(px, px),
  renderEmpty: (_kind, _look, size) => blankSvg(EMPTY_ART_PX[size], EMPTY_ART_PX[size]),
};

const INSTANT_PORTAL: PreparedPortal = {
  cover: () => Promise.resolve(),
  reveal: () => Promise.resolve(),
  dispose: () => undefined,
};

/** A director with no layers: the engine swaps under no cover, instantly. */
export const INSTANT_DIRECTOR: PortalDirector = {
  duration: 0,
  coverAt: 0,
  revealAt: 0,
  prepare: () => Promise.resolve(INSTANT_PORTAL),
};

export const DEFAULT_PORTAL_KIT: PortalKit = {
  spacePortal: INSTANT_DIRECTOR,
  quickPortal: INSTANT_DIRECTOR,
  handoff: INSTANT_DIRECTOR,
  peerAccent: () => [],
  switchAccent: (ctx) => {
    const element = ctx.root.ownerDocument.createElement("div");
    return Promise.resolve({ element, play: () => [], dispose: () => element.remove() });
  },
};
