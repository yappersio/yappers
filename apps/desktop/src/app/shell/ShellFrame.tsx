// The shell frame (design-system 9.1 to 9.3, 9.8; plan 5.6). It builds the
// region nodes -- world, wordmark, system navigation, switcher, search,
// status, window controls, nav column, stage, context column -- and hands
// them to the active pack's `ShellLayout`, which places them however its
// experience's mockup needs (grid areas, floating or overlapping regions,
// wrappers and frames) while the DOM order stays the one of 9.2. Nothing
// here fixes an arrangement or a size: region sizes come from the
// experience's tokens and the default layout's grid lives in
// styles/app/shell.css, which every skin outranks.
//
// It also owns what the regions share: the stable hosts the route slots
// portal into, the width classes of 9.8 (icon-only navigation, the docked
// or overlay context column, the nav drawer), the portal's region parts and
// world, the shortcuts the shell answers, and focus after keyboard-initiated
// route changes. This module registers the shell-level default decor.
//
// The nav column, the stage (with the routed view) and the context column
// render into region hosts created once and handed to the layout as
// placeholders that adopt them, so a pack's layout replacing the default (at
// idle after first paint, or in an experience switch) remounts only its own
// wrappers: route state, drafts, scroll positions and the nav footer stay.

import {
  lazy, memo, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState,
  type ReactNode, type RefObject,
} from "react";
import { createPortal } from "react-dom";
import { Outlet, useLocation, useNavigate } from "react-router";
import { useStore } from "zustand";

import type { AppSnapshot, ProfileSnapshot } from "../../bridge/backend";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { toggleActiveCallFlag } from "../../features/calls/callShortcuts";
import { DmCallChip } from "../../features/messages/calls/DmCallChip";
import { MirrorRevokedToast } from "../../features/scopedSpaces/ScopedMirrorControl";
import { PerfTourHost } from "../../features/perfDiagnostics/PerfTourHost";
import { useI18n } from "../../i18n/I18nProvider";

import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { getThemePack } from "../../shared/theme/packRegistry";
import { trackMorphPresses } from "../../shared/ui/motion/morphOrigin";
import { DockMotionContext, type DockMotion } from "./dockMotionContext";
import { loadContextDockMotion } from "./loadDockMotion";
import { isShort, widthClass } from "../../shared/theme/breakpoints";
import { registerDefaultDecor, useDecor, useOptionalDecor, type DeviceState }
  from "../../shared/theme/decorSlots";
import type { WorldHandle } from "../../shared/theme/themePack";
import { portalStore, setPortalRegions } from "../../shared/ui/portal/portalStore";
import { portalNavTargets } from "./portalNavTargets";
import { registerPortalWorld } from "../../shared/ui/portal/worldSlots";
import { useHomePlace, useSpaceArt, type PlaceRef } from "../../state/appearance/spaceArtStore";
import { CommandSurface, toggleCommandPalette } from "../command/CommandSurface";
import { buildSettingsRoute, productLocationState } from "../router/routeDescriptors";
import { ContextColumn, type ContextMode } from "./ContextColumn";
import { ChannelListDecor } from "./decor-defaults/ChannelListDecor";
import { ContextCard } from "./decor-defaults/ContextCard";
import { HomeHero } from "./decor-defaults/HomeHero";
import { LinkMap } from "./decor-defaults/LinkMap";
import { OnboardingStage } from "./decor-defaults/OnboardingStage";
import { ShellLayout } from "./decor-defaults/ShellLayout";
import { SpaceHeader } from "./decor-defaults/SpaceHeader";
import { SpacePeek } from "./decor-defaults/SpacePeek";
import { SpaceSwitcher } from "./decor-defaults/SpaceSwitcher";
import { VoiceStageDecor } from "./decor-defaults/VoiceStageDecor";
import { WorldBackdrop } from "./decor-defaults/WorldBackdrop";
import { ConnectivityNotice } from "./ConnectivityNotice";
import { HealthNotice } from "./HealthNotice";
import { captureHostState, moveHost, restoreHostState, type HostState } from "./hostMove";
import { NavColumn, type NavColumnParts } from "./NavColumn";
import { cycleRegion, trackRegionFocus } from "./regionFocus";
import { RelayStatusToast } from "./RelayStatusToast";
import {
  ContextColumnContext,
  ContextSlot,
  DEFAULT_OPT_INS,
  isCompactNav,
  readShellOptIns,
  RegionHostsContext,
  ScenePlacementContext,
  sameOptIns,
  ShellDrawerContext,
  ShellMetricsContext,
  shouldDockContext,
  STAGE_MIN_WITH_CONTEXT,
  useContextColumnSuspended,
  useContextToggleOwned,
  useNavCollapsedMark,
  useRouteContextPresent,
  useSlotDefaultShown,
  useSlotLabel,
  useSlotUserText,
  type ContextColumnControl,
  type RegionHosts,
  type ShellDrawer,
  type ShellMetrics,
  type ShellOptIns,
} from "./RegionSlots";
import { useRouteTransition } from "./routeTransition";
import { shellRouteLabel, shellRouteOf, type WorldRoute } from "./shellRoute";
import { registerShortcut } from "./shortcuts";
import { ShortcutsDialog, openShortcutsDialog } from "./ShortcutsDialog";
import type { SpaceHeaderFacts } from "./spacePresence";
import { focusStageArrival, spaceIdOfPath, useSpaceTravel } from "./spaceTravel";
import { StageFrame } from "./StageFrame";
import { StatusPill } from "./StatusPill";
import { SwitcherHost, useSwitcherItems } from "./SwitcherHost";
import type { SwitcherSpaceItem } from "./switcherModel";
import { adjacentSpace, switcherSpaceOrder } from "./switcherModel";
import { useSwitcherPrefetch } from "./switcherPrefetch";
import { SystemNav } from "./SystemNav";
import { NetworkPanel } from "../../features/home/HomeContext";
import { Brand, HeaderActivityToggle, HeaderSearch } from "./TitleStrip";
import { HeaderDownloads } from "./HeaderDownloads";
import type { SwitcherProps, SwitcherStatus } from "./useSwitcherItem";
import { VoiceChip } from "./VoiceChip";
import { WindowControls } from "./WindowControls";
import { syncAnatomy, anatomyProps } from "../../shared/ui/anatomy";
import { UnusedDevicesStrip } from "./UnusedDevicesStrip";

// ---------------------------------------------------------------------------
// The shell-level slot contracts (design-system 2.7), completing P1A's empty
// interfaces by declaration merging.

export type { WorldRoute };

/** A region a layout may frame: its wrapper then animates with the region through portals. */
export type ShellRegion = "nav" | "stage" | "context" | "chrome";

/** The network facts a context card may show (only what the backend reports). */
export interface NetworkSummary {
  network: AppSnapshot["backend"]["network"]["state"];
  storageDegraded: boolean;
}

/** Voice links of the call this device is in, by path. */
export interface VoiceLinkSummary {
  direct: number;
  relayed: number;
  connecting: number;
}

export interface DeviceSummary {
  id: string;
  label: string;
  state: DeviceState;
  local: boolean;
}

export interface HomeHeroProfile {
  accountId: string;
  displayName: string | null;
  status: string | null;
}

declare module "../../shared/theme/decorSlots" {
  interface ShellLayoutProps {
    /** Below 900 px the nav drawer's toggle, then the decorative wordmark. */
    brand: ReactNode;
    /**
     * The same, with the wordmark as the Home link (Open Sky, Pixel City,
     * Horizon): a layout places `home` instead of `brand` and hides the
     * system navigation's Home entry (`data-destination="home"`).
     */
    home: ReactNode;
    sysnav: ReactNode;
    switcher: ReactNode;
    search: ReactNode;
    /** The status pill, then the compact voice chip. */
    status: ReactNode;
    windowControls: ReactNode;
    nav: ReactNode;
    stage: ReactNode;
    context: ReactNode;
    world: ReactNode;
    /** The title strip's landmark name; the element carrying it gets `data-region="banner"`. */
    bannerLabel: string;
    /**
     * Registers a wrapper or frame the layout draws around a region, so a
     * portal animates it with the region: for `stage`, `context` and `chrome`
     * it stands in for the region; for `nav` it joins the animated parts (the
     * nav footer travels with them). A layout that dissolves the title
     * strip's box (`display: contents`) registers its visible chrome here.
     * `null` unregisters: once the commit has run, frames that left the
     * document are dropped and the regions are published again.
     */
    regionFrame(region: ShellRegion, element: HTMLElement | null): void;
  }
  interface WorldBackdropProps {
    place: PlaceRef;
    route: WorldRoute;
    /** Receives the world's A/B slot handle for portals (`null` on unmount). */
    handleRef(handle: WorldHandle | null): void;
  }
  interface SpaceSwitcherProps extends SwitcherProps {}
  interface SpacePeekProps {
    item: SwitcherSpaceItem;
    anchor: HTMLElement | null;
  }
  interface SpaceHeaderProps {
    space: { id: string; name: string; code: string };
    place: PlaceRef;
    /** The Space's channel list: loading, shown, refreshing in the background, or failed. */
    status: "loading" | "ready" | "refreshing" | "error";
    /**
     * Member and online counts and this device's live sessions
     * (`useSpaceHeaderFacts`): only what the app can prove; each is `null`
     * while unknown; absent where a view has none (a gallery specimen).
     */
    facts?: SpaceHeaderFacts;
    /** Retries the failed load behind `status: "error"`. */
    onRetry?(): void;
  }
  interface OnboardingStageProps {
    step: string;
    place: PlaceRef;
    children: ReactNode;
  }
  interface HomeHeroProps {
    place: PlaceRef;
    profile: HomeHeroProfile | null;
    children?: ReactNode;
  }
  interface ContextCardProps {
    network: NetworkSummary;
    voiceLinks: VoiceLinkSummary | null;
    devices: DeviceSummary[];
  }
}

registerDefaultDecor("ShellLayout", ShellLayout);
registerDefaultDecor("WorldBackdrop", WorldBackdrop);
registerDefaultDecor("SpaceSwitcher", SpaceSwitcher);
registerDefaultDecor("SpacePeek", SpacePeek);
registerDefaultDecor("SpaceHeader", SpaceHeader);
registerDefaultDecor("ChannelListDecor", ChannelListDecor);
registerDefaultDecor("LinkMap", LinkMap);
registerDefaultDecor("VoiceStageDecor", VoiceStageDecor);
registerDefaultDecor("OnboardingStage", OnboardingStage);
registerDefaultDecor("HomeHero", HomeHero);
registerDefaultDecor("ContextCard", ContextCard);

// ---------------------------------------------------------------------------
// Hosts and metrics.

function createHosts(): RegionHosts {
  const host = (name: string) => {
    const element = document.createElement("div");
    element.dataset.scope = "shell";
    element.dataset.part = `${name}-slot`;
    syncAnatomy(element);
    return element;
  };
  return {
    navHeader: host("nav-header"),
    nav: host("nav"),
    stageHeader: host("stage-header"),
    stageNotice: host("stage-notice"),
    context: host("context"),
  };
}

type ContentRegion = "nav" | "stage" | "context";

/** The stable elements the nav column, the stage and the context column render into. */
type ContentHosts = Readonly<Record<ContentRegion, HTMLElement>>;

function createContentHosts(): ContentHosts {
  const host = (region: ContentRegion) => {
    const element = document.createElement("div");
    element.dataset.scope = "shell";
    element.dataset.part = "region-host";
    syncAnatomy(element);
    element.dataset.host = region;
    return element;
  };
  return { nav: host("nav"), stage: host("stage"), context: host("context") };
}

/** What a parked host held (focus, scroll offsets), restored when it is adopted again. */
const parkedState = new WeakMap<HTMLElement, HostState>();

/**
 * The layout's placeholder for a region: it adopts the region's stable host.
 * When the layout is replaced, React detaches the old placeholder's ref
 * before removing it: the host is parked in the shell root (still connected)
 * and adopted by the new placeholder in the same commit. `moveBefore` keeps
 * focus and animations through both moves; scroll offsets (and, without
 * `moveBefore`, focus) are saved at parking and restored at adoption.
 */
function RegionMount({
  region,
  host,
  holder,
}: {
  region: ContentRegion;
  host: HTMLElement;
  holder: RefObject<HTMLElement | null>;
}) {
  const adopt = useCallback(
    (element: HTMLDivElement | null) => {
      if (element === null) return undefined;
      if (host.parentElement !== element) {
        const saved = parkedState.get(host);
        parkedState.delete(host);
        moveHost(element, host);
        if (saved !== undefined) restoreHostState(saved);
      }
      return () => {
        const park = holder.current;
        if (park === null || !park.isConnected || !host.isConnected) return;
        parkedState.set(host, captureHostState(host));
        moveHost(park, host);
      };
    },
    [holder, host],
  );
  return <div ref={adopt} {...anatomyProps("div", {
        "data-scope": "shell",
        "data-part": "region-mount",
        "data-mount": region,
      })} />;
}

interface MeasuredMetrics extends ShellMetrics {
  dockContext: boolean;
}

function metricsFor(
  width: number,
  height: number,
  dockContext: boolean,
  optIns: ShellOptIns,
): MeasuredMetrics {
  const size = widthClass(width);
  return {
    ...optIns,
    width: size,
    short: isShort(height),
    compactNav: isCompactNav(width, optIns),
    drawer: size === "compact",
    dockContext,
  };
}

function sameMetrics(a: MeasuredMetrics, b: MeasuredMetrics): boolean {
  return (
    a.width === b.width &&
    a.short === b.short &&
    a.compactNav === b.compactNav &&
    a.dockContext === b.dockContext &&
    sameOptIns(a, b)
  );
}

function cssLength(style: CSSStyleDeclaration, property: string): number {
  return Number.parseFloat(style.getPropertyValue(property)) || 0;
}

/**
 * The width classes of the shell's own box, and whether the context column
 * docks, judged on the stage's real width (observed, never per frame). The
 * experience's opt-ins are read again when the experience changes.
 */
function useMeasuredMetrics(
  root: RefObject<HTMLElement | null>,
  stage: RefObject<HTMLElement | null>,
  context: RefObject<HTMLElement | null>,
): MeasuredMetrics {
  const experience = useStore(appliedAppearanceStore, (state) => state.effective.experience);
  const [metrics, setMetrics] = useState<MeasuredMetrics>(() =>
    typeof window === "undefined"
      ? metricsFor(1440, 900, true, DEFAULT_OPT_INS)
      : metricsFor(
          window.innerWidth,
          window.innerHeight,
          widthClass(window.innerWidth) !== "wide",
          DEFAULT_OPT_INS,
        ),
  );
  useLayoutEffect(() => {
    const element = root.current;
    if (element === null) return undefined;
    let dockedWidth: number | null = null;
    const update = () => {
      const style = getComputedStyle(element);
      const standardDock = style.getPropertyValue("--hub-context-dock-standard").trim() === "true";
      const docked = element.dataset.context === "docked";
      const column = context.current;
      // Opted-in layout policy uses logical boxes, unaffected by its native FLIP/zoom.
      if (docked && column !== null) dockedWidth = standardDock ? column.offsetWidth : column.getBoundingClientRect().width;
      const dock = shouldDockContext(
        widthClass(element.clientWidth),
        (standardDock ? stage.current?.offsetWidth : stage.current?.getBoundingClientRect().width) ?? element.clientWidth,
        docked,
        dockedWidth ?? cssLength(style, "--hub-layout-aside-w"),
        cssLength(style, "--hub-layout-gap"),
        cssLength(style, "--hub-context-stage-min") || STAGE_MIN_WITH_CONTEXT,
        standardDock,
      );
      const optIns = readShellOptIns((property) => style.getPropertyValue(property).trim());
      const next = metricsFor(element.clientWidth, element.clientHeight, dock, optIns);
      setMetrics((current) => (sameMetrics(current, next) ? current : next));
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(element);
    if (stage.current !== null) observer.observe(stage.current);
    if (context.current !== null) observer.observe(context.current);
    return () => observer.disconnect();
  }, [context, experience, root, stage]);
  return metrics;
}

// ---------------------------------------------------------------------------
// Shortcuts the shell answers (design-system 8.4).

function useShellShortcuts({
  accountId,
  spaces,
  currentSpaceId,
}: {
  accountId: string;
  spaces: readonly SwitcherSpaceItem[];
  currentSpaceId: string | null;
}) {
  const navigate = useNavigate();
  const travel = useSpaceTravel();
  const latest = useRef({ accountId, spaces, currentSpaceId, navigate, travel });
  latest.current = { accountId, spaces, currentSpaceId, navigate, travel };

  useEffect(() => {
    const go = (space: SwitcherSpaceItem | null | undefined) => {
      if (space === null || space === undefined) return false;
      latest.current.travel({ spaceId: space.spaceId, quick: true, keyboard: true });
      return true;
    };
    const unregister = [
      registerShortcut({
        scope: "shell",
        id: "palette",
        keys: [{ key: "k", ctrl: true }],
        editable: true,
        modal: true,
        run: () => toggleCommandPalette(null),
      }),
      registerShortcut({
        scope: "shell",
        id: "settings",
        keys: [{ key: ",", ctrl: true }],
        editable: true,
        run: () => {
          void latest.current.navigate(buildSettingsRoute("profile"), {
            state: productLocationState(latest.current.accountId),
          });
        },
      }),
      registerShortcut({
        scope: "shell",
        id: "shortcuts",
        keys: [{ key: "/", ctrl: true }],
        editable: true,
        run: () => openShortcutsDialog(),
      }),
      registerShortcut({
        scope: "shell",
        id: "nextRegion",
        keys: [{ key: "F6" }],
        editable: true,
        run: () => cycleRegion(document, 1),
      }),
      registerShortcut({
        scope: "shell",
        id: "previousRegion",
        keys: [{ key: "F6", shift: true }],
        editable: true,
        run: () => cycleRegion(document, -1),
      }),
      registerShortcut({
        scope: "shell",
        id: "previousSpace",
        keys: [{ key: "ArrowUp", ctrl: true, alt: true }],
        editable: true,
        run: () => go(adjacentSpace(latest.current.spaces, latest.current.currentSpaceId, -1)),
      }),
      registerShortcut({
        scope: "shell",
        id: "nextSpace",
        keys: [{ key: "ArrowDown", ctrl: true, alt: true }],
        editable: true,
        run: () => go(adjacentSpace(latest.current.spaces, latest.current.currentSpaceId, 1)),
      }),
      registerShortcut({
        scope: "shell",
        id: "spaceByNumber",
        keys: ["1", "2", "3", "4", "5", "6", "7", "8", "9"].map((key) => ({ key, ctrl: true })),
        editable: true,
        run: (_event, keys) => go(latest.current.spaces[Number(keys.key) - 1]),
      }),
      registerShortcut({
        scope: "shell",
        id: "mute",
        keys: [{ key: "m", ctrl: true, shift: true }],
        editable: true,
        modal: true,
        run: () => toggleActiveCallFlag("mute"),
      }),
      registerShortcut({
        scope: "shell",
        id: "deafen",
        keys: [{ key: "d", ctrl: true, shift: true }],
        editable: true,
        modal: true,
        run: () => toggleActiveCallFlag("deafen"),
      }),
    ];
    return () => unregister.forEach((stop) => stop());
  }, []);
}

/** Whether the latest input was the keyboard (route changes then move focus to the stage heading, 8.3). */
function useKeyboardModality(): RefObject<boolean> {
  const keyboard = useRef(false);
  useEffect(() => {
    const onKey = () => {
      keyboard.current = true;
    };
    const onPointer = () => {
      keyboard.current = false;
    };
    window.addEventListener("keydown", onKey, { capture: true });
    window.addEventListener("pointerdown", onPointer, { capture: true });
    return () => {
      window.removeEventListener("keydown", onKey, { capture: true });
      window.removeEventListener("pointerdown", onPointer, { capture: true });
    };
  }, []);
  return keyboard;
}

interface DrawerState {
  open: boolean;
  focusVoice: boolean;
  opener: HTMLElement | null;
}

const DRAWER_CLOSED: DrawerState = { open: false, focusVoice: false, opener: null };

const LazyContextDockMotionOwner = lazy(() => loadContextDockMotion().then((module) => ({
  default: module.ContextDockMotionOwner,
})));

// ---------------------------------------------------------------------------

export interface ShellFrameProps {
  accountId: string;
  profile: ProfileSnapshot | null;
  backend: AppSnapshot["backend"];
  spaces: readonly ScopedSpaceSummary[];
  /** The Space list query's state, for the switcher's skeleton and error items. */
  listStatus: SwitcherStatus;
}

/**
 * Memoised, and every region it hands the layout is a memoised element: a commit that changes
 * one store (a Space's channels, the canonical snapshot) re-renders the parts that read it,
 * not the whole nav column, switcher and stage.
 */
export const ShellFrame = memo(function ShellFrame({
  accountId, profile, backend, spaces, listStatus,
}: ShellFrameProps) {
  const { messages } = useI18n();
  const [dockMotion, setDockMotion] = useState<DockMotion | null>(null);
  const location = useLocation();
  const route = shellRouteOf(location.pathname);
  const currentSpaceId = spaceIdOfPath(location.pathname);
  const [hosts] = useState<RegionHosts | null>(() => (typeof document === "undefined" ? null : createHosts()));
  const [contentHosts] = useState<ContentHosts | null>(() =>
    typeof document === "undefined" ? null : createContentHosts(),
  );
  const root = useRef<HTMLDivElement>(null);
  const Shader = useOptionalDecor("ShaderLayer");

  // -- regions for portals --------------------------------------------------------
  const navSurface = useRef<HTMLDivElement>(null);
  const navHeader = useRef<HTMLDivElement>(null);
  const navContent = useRef<HTMLDivElement>(null);
  const navFooter = useRef<HTMLDivElement>(null);
  const nav = useMemo<NavColumnParts>(
    () => ({ surface: navSurface, header: navHeader, content: navContent, footer: navFooter }),
    [],
  );
  const stage = useRef<HTMLElement>(null);
  const stageContent = useRef<HTMLDivElement>(null);
  const scenePlacement = useMemo(() => ({ stage: stageContent, navHeader: nav.header, nav: nav.content }), []);
  const context = useRef<HTMLDivElement | null>(null);
  const frames = useRef(new Map<ShellRegion, HTMLElement>());
  const navFrames = useRef(new Set<HTMLElement>());

  const measured = useMeasuredMetrics(root, stage, context);
  // Readers see a new object only when a field they read changes (the
  // context column's docking is the frame's own).
  const metrics = useMemo<ShellMetrics>(
    () => ({
      width: measured.width,
      short: measured.short,
      compactNav: measured.compactNav,
      drawer: measured.drawer,
      labelsFrom: measured.labelsFrom,
      iconsOnly: measured.iconsOnly,
      switcherOrientation: measured.switcherOrientation,
      statusDetail: measured.statusDetail,
    }),
    [
      measured.compactNav,
      measured.drawer,
      measured.iconsOnly,
      measured.labelsFrom,
      measured.short,
      measured.statusDetail,
      measured.switcherOrientation,
      measured.width,
    ],
  );

  // -- nav drawer (below 900 px) ------------------------------------------------
  const [drawerState, setDrawerState] = useState<DrawerState>(DRAWER_CLOSED);
  const drawer = useMemo<ShellDrawer>(
    () => ({
      open: drawerState.open,
      setOpen: (open, focus) =>
        setDrawerState(
          open
            ? {
                open,
                focusVoice: focus === "voice",
                opener: document.activeElement instanceof HTMLElement ? document.activeElement : null,
              }
            : DRAWER_CLOSED,
        ),
    }),
    [drawerState.open],
  );
  useEffect(() => {
    setDrawerState(DRAWER_CLOSED);
  }, [location.pathname]);
  // Leaving drawer mode closes the drawer, so it never reopens by itself (a
  // modal trap) when the window narrows again.
  useEffect(() => {
    if (!metrics.drawer) setDrawerState(DRAWER_CLOSED);
  }, [metrics.drawer]);
  // A route's folded nav column (Canvas, #110) marks the frame without re-rendering it.
  useNavCollapsedMark(root, !metrics.drawer);

  // -- context column -------------------------------------------------------------
  const contextTitle = useSlotLabel("context");
  const contextTitleName = useSlotUserText("context");
  const routeContext = useRouteContextPresent();
  const routeContextDefaultShown = useSlotDefaultShown("context");
  const [networkOpen, setNetworkOpen] = useState(false);
  // null until the user shows or hides the docked column: the route's own default holds
  // until then, so a voice room starts closed while an open choice made elsewhere stays open.
  const [dockedChoice, setDockedChoice] = useState<boolean | null>(null);
  const [overlayOpen, setOverlayOpen] = useState(false);
  // Canvas floats its panels over the windows, so its grid never reflows (0.0.1 test #151).
  const canvas = route === "workspaces";
  const contextMode: ContextMode = contextTitle === null ? "none"
    : measured.dockContext && !canvas ? "docked" : "overlay";
  const contextSuspended = useContextColumnSuspended();
  // A route with its own context control (a Space room header's people icon) hides the title bar's
  // toggle; its box stays, so no header icon moves between pages.
  const contextToggleOwned = useContextToggleOwned();
  const contextShown =
    !contextSuspended && (contextMode === "docked"
      ? (dockedChoice ?? routeContextDefaultShown ?? true)
      : contextMode === "overlay" && overlayOpen);
  const contextColumn = useMemo<ContextColumnControl>(
    () => ({
      mode: contextMode,
      shown: contextShown,
      suspended: contextSuspended,
      reveal: () => {
        // A newly chosen panel registers its mode after the click that revealed it.
        setDockedChoice(true);
        setOverlayOpen(true);
      },
      hide: () => {
        setDockedChoice(false);
        setOverlayOpen(false);
      },
    }),
    [contextMode, contextShown, contextSuspended],
  );
  useEffect(() => {
    if (contextTitle === null) setOverlayOpen(false);
  }, [contextTitle]);

  // What the portal engine animates. The content regions are stable; the
  // title strip and any frame belong to the layout, so the regions are
  // published again whenever the layout changes, dropping frames it removed.
  const publishRegions = useCallback(() => {
    for (const [region, element] of frames.current) if (!element.isConnected) frames.current.delete(region);
    for (const element of navFrames.current) if (!element.isConnected) navFrames.current.delete(element);
    // The nav footer is part of the nav region: it travels with the nav
    // sheets through a portal (design-system 5.3.9, as amended).
    const parts = [nav.surface.current, nav.header.current, nav.content.current, nav.footer.current].filter(
      (element): element is HTMLDivElement => element !== null,
    );
    const stageElement = frames.current.get("stage") ?? stage.current;
    const contextElement = frames.current.get("context") ?? context.current;
    const chrome =
      frames.current.get("chrome") ?? root.current?.querySelector<HTMLElement>('[data-region="banner"]') ?? null;
    if (stageElement === null || contextElement === null || chrome === null) return;
    const box = parts.map((part) => part.closest<HTMLElement>('[data-scope="shell"][data-part="nav"]'))
      .find((part) => part?.isConnected) ?? null;
    const navTargets = portalNavTargets([...parts, ...navFrames.current], box?.isConnected ? box : null,
      getThemePack(appliedAppearanceStore.getState().effective.experience).navOrientation === "vertical");
    setPortalRegions({ nav: navTargets, stage: stageElement, context: contextElement, chrome });
    // The refs are stable; only the registered frames change what is published.
  }, []);

  const regionFrame = useCallback(
    (region: ShellRegion, element: HTMLElement | null) => {
      if (element === null) {
        // A ref detaches before its element leaves the document: prune once
        // the commit has run.
        if (region !== "nav") frames.current.delete(region);
        queueMicrotask(publishRegions);
        return;
      }
      if (region === "nav") navFrames.current.add(element);
      else frames.current.set(region, element);
      publishRegions();
    },
    [publishRegions],
  );

  const worldRelease = useRef<(() => void) | null>(null);
  const handleWorld = useCallback((handle: WorldHandle | null) => {
    worldRelease.current?.();
    worldRelease.current = handle === null ? null : registerPortalWorld(handle);
  }, []);

  // -- switcher, prefetch, shortcuts, focus ---------------------------------------
  const switcher = useSwitcherItems({ accountId, spaces, listStatus });
  useSwitcherPrefetch(accountId, listStatus === "ready" ? spaces : null);
  const spaceOrder = useMemo(() => switcherSpaceOrder(switcher.items), [switcher.items]);
  useShellShortcuts({ accountId, spaces: spaceOrder, currentSpaceId });
  useEffect(() => trackRegionFocus(document), []);
  // Side panels, sheets and dialogs grow out of the control the reader pressed (morphOrigin.ts).
  useEffect(() => trackMorphPresses(document), []);

  const keyboard = useKeyboardModality();
  const routeKey = `${route}:${currentSpaceId ?? ""}`;
  // A page switch's entrance plays in the stage and the nav column's header and content.
  const pageRegions = useMemo(() => [stage, nav.header, nav.content], []);
  useRouteTransition(routeKey, pageRegions);
  const lastRouteKey = useRef(routeKey);
  useLayoutEffect(() => {
    if (lastRouteKey.current === routeKey) return;
    lastRouteKey.current = routeKey;
    // A navigation inside a portal belongs to the travel, which moves focus
    // once it has arrived (8.3).
    if (keyboard.current && portalStore.getState().phase === "idle") focusStageArrival(document, false);
  }, [keyboard, routeKey]);

  // -- world and layout ---------------------------------------------------------------
  const homePlace = useHomePlace();
  const spacePlace = useSpaceArt(currentSpaceId ?? "");
  const World = useDecor("WorldBackdrop");
  const Layout = useDecor("ShellLayout");
  const routeLabel = shellRouteLabel(route, messages.shell);

  useLayoutEffect(() => {
    publishRegions();
    return () => setPortalRegions(null);
  }, [Layout, publishRegions]);

  // -- regions: memoised elements, so a layout render does not re-render them ------------------
  const navHosts = useMemo(() => ({ header: hosts?.navHeader ?? null, content: hosts?.nav ?? null }),
    [hosts]);
  const navNode = useMemo(() => (
    <NavColumn
      accountId={accountId}
      profile={profile}
      spaces={spaces}
      routeLabel={routeLabel}
      hosts={navHosts}
      parts={nav}
      focusVoice={drawerState.focusVoice}
      opener={drawerState.opener}
    />
  ), [accountId, drawerState.focusVoice, drawerState.opener, nav, navHosts, profile, routeLabel, spaces]);
  // The outlet follows the route through the router's context, not through this element.
  const stageNode = useMemo(() => (
    <StageFrame
      pathname={location.pathname}
      headerHost={hosts?.stageHeader ?? null}
      noticeHost={hosts?.stageNotice ?? null}
      stageRef={stage}
      contentRef={stageContent}
    >
      <Outlet />
    </StageFrame>
  ), [hosts, location.pathname]);
  const contextShownChange = useCallback((shown: boolean) => {
    // The choice belongs to the column, not to one of its two presentations: the docked
    // column and the overlay sheet both follow it when the window crosses the docking width.
    setDockedChoice(shown);
    setOverlayOpen(shown);
  }, []);
  const contextRef = useCallback((element: HTMLDivElement | null) => {
    context.current = element;
  }, []);
  const contextNode = useMemo(() => (
    <ContextColumn
      mode={contextMode}
      title={contextTitle}
      titleName={contextTitleName}
      host={hosts?.context ?? null}
      shown={contextShown}
      onShownChange={contextShownChange}
      regionRef={contextRef}
      floating={canvas}
    />
  ), [canvas, contextMode, contextRef, contextShown, contextShownChange, contextTitle, contextTitleName, hosts]);
  const navRegion = useMemo(() => contentHosts === null ? navNode
    : <RegionMount region="nav" host={contentHosts.nav} holder={root} />, [contentHosts, navNode]);
  const stageRegion = useMemo(() => contentHosts === null ? stageNode
    : <RegionMount region="stage" host={contentHosts.stage} holder={root} />, [contentHosts, stageNode]);
  const contextRegion = useMemo(() => contentHosts === null ? contextNode
    : <RegionMount region="context" host={contentHosts.context} holder={root} />,
  [contentHosts, contextNode]);
  const worldPlace = currentSpaceId === null ? homePlace : spacePlace;
  const worldNode = useMemo(() => <World place={worldPlace} route={route} handleRef={handleWorld} />,
    [World, handleWorld, route, worldPlace]);
  const brandNode = useMemo(() => <Brand accountId={accountId} />, [accountId]);
  const homeNode = useMemo(() => <Brand homeFor={accountId} accountId={accountId} />, [accountId]);
  const sysnavNode = useMemo(() => <SystemNav accountId={accountId} />, [accountId]);
  const switcherNode = useMemo(() => <SwitcherHost accountId={accountId} data={switcher} />,
    [accountId, switcher]);
  // The activity toggle (#138): the route's own column where it has one, else the shell's network
  // panel, which stays open from page to page until the toggle closes it.
  const toggleContext = useCallback(() => {
    if (contextShown) {
      if (!routeContext) setNetworkOpen(false);
      else {
        setDockedChoice(false);
        setOverlayOpen(false);
      }
      return;
    }
    if (!routeContext) setNetworkOpen(true);
    setDockedChoice(true);
    setOverlayOpen(true);
  }, [contextShown, routeContext]);
  const searchNode = useMemo(() => <>
    <HeaderSearch />
    <HeaderDownloads accountId={accountId} />
    <HeaderActivityToggle shown={contextShown} docked={contextMode === "docked"}
      hidden={contextToggleOwned} onToggle={toggleContext} />
  </>, [accountId, contextMode, contextShown, contextToggleOwned, toggleContext]);
  const network = backend.network.state;
  const storageDegraded = backend.contentStorageDegraded;
  const statusNode = useMemo(() => (
    <div {...anatomyProps("div", {
      "data-scope": "shell",
      "data-part": "status",
    })} >
      <StatusPill
        network={network}
        storageDegraded={storageDegraded}
        detail={metrics.statusDetail}
        hideHealthy
      />
      {metrics.drawer && <VoiceChip accountId={accountId} spaces={spaces} />}
      {metrics.drawer && <DmCallChip />}
    </div>
  ), [accountId, metrics.drawer, metrics.statusDetail, network, spaces, storageDegraded]);
  const windowControlsNode = useMemo(() => <WindowControls />, []);
  const dockMotionOwner = useMemo(() => (
    <Suspense fallback={null}>
      <LazyContextDockMotionOwner root={root} onMotion={setDockMotion} />
    </Suspense>
  ), []);
  const shellHosts = useMemo(() => <>
    <ShortcutsDialog />
    <CommandSurface />
    <PerfTourHost accountId={accountId} />
    <RelayStatusToast />
    <MirrorRevokedToast />
    <HealthNotice />
    <ConnectivityNotice />
    <UnusedDevicesStrip accountId={accountId} />
  </>, [accountId]);

  return (
    <ShellMetricsContext.Provider value={metrics}>
      <ContextColumnContext.Provider value={contextColumn}>
        <ShellDrawerContext.Provider value={drawer}>
          <RegionHostsContext.Provider value={hosts}>
            <ScenePlacementContext.Provider value={scenePlacement}>
            <DockMotionContext.Provider value={dockMotion}>
              {dockMotionOwner}
            <div ref={root} {...anatomyProps("div", {
        "data-scope": "shell",
        "data-part": "root",
        "data-route": route,
        "data-width": metrics.width,
        "data-sysnav": metrics.compactNav ? "icons" : "labels",
        "data-short": metrics.short ? "" : undefined,
        "data-context": contextMode === "docked" && contextShown ? "docked" : contextMode === "none" ? "none" : "released",
        "data-drawer": metrics.drawer ? (drawer.open ? "open" : "closed") : undefined,
      })} >
              <Layout
                bannerLabel={messages.shell.regions.banner}
                regionFrame={regionFrame}
                world={worldNode}
                brand={brandNode}
                home={homeNode}
                sysnav={sysnavNode}
                switcher={switcherNode}
                search={searchNode}
                status={statusNode}
                windowControls={windowControlsNode}
                nav={navRegion}
                stage={stageRegion}
                context={contextRegion}
              />
              {contentHosts !== null && (
                <>
                  {createPortal(navNode, contentHosts.nav, "nav")}
                  {createPortal(stageNode, contentHosts.stage, "stage")}
                  {createPortal(contextNode, contentHosts.context, "context")}
                </>
              )}
            </div>
            {Shader && <Shader shell={root} routeKey={routeKey} />}
            </DockMotionContext.Provider>
            {shellHosts}
            {networkOpen && !routeContext && (
              <ContextSlot fallback title={messages.home.contextTitle}><NetworkPanel /></ContextSlot>
            )}
            </ScenePlacementContext.Provider>
          </RegionHostsContext.Provider>
        </ShellDrawerContext.Provider>
      </ContextColumnContext.Provider>
    </ShellMetricsContext.Provider>
  );
});
