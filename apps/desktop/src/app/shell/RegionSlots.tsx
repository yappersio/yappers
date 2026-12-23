// Route slots (design-system 9.3). Routes render their stage content in place
// (the router's Outlet inside the stage) and their nav, stage-header, stage
// notice and context content through these slots, which portal into the
// shell's hosts.
// The hosts are stable elements the shell creates once and moves into its
// regions, so a slot's content never remounts when the context column turns
// from docked to overlay. Without a host (unit tests, renderToStaticMarkup)
// a slot renders its children inline, so markup tests keep working.
//
// A mounted slot also registers what the shell needs to know about it: the
// nav column's accessible name and the context column's title. A route that
// renders no ContextSlot releases the context column; the registration runs
// in a layout effect, so the grid commits once, at the route change.

import {
  createContext,
  useContext,
  useId,
  useLayoutEffect,
  useSyncExternalStore,
  type ReactNode,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";

import type { WidthClass } from "../../shared/theme/breakpoints";
import type { SwitcherOrientation } from "./useSwitcherKeyboard";

/** The system destinations (design-system 9.4), Settings aside. */
export type SystemDestination = "home" | "messages" | "workspaces" | "people" | "spaces" | "activity" | "devices";

/**
 * What an experience opts into on the shell root, as custom properties the
 * shell reads at each measure and on every experience change (behaviour, not
 * only looks, so CSS alone cannot carry it).
 */
export interface ShellOptIns {
  /**
   * The width, in px, from which a vertical system navigation shows its labels
   * where the experience names one (`--hub-sysnav-labels-from: 1440`, Horizon's
   * rail, whose labels take a column of their own); `null` for the shell's
   * default. Below it the rail is icons with label tooltips. A horizontal row
   * measures its own fit (`useHorizontalNavFit`).
   */
  labelsFrom: number | null;
  /** The experience keeps its system navigation icon-only at every width with label tooltips
   * (`--hub-sysnav-icons-only: 1`, decision 2026-12-01). */
  iconsOnly: boolean;
  /**
   * The switcher's axis: horizontal, unless the experience stacks it
   * (`--hub-switcher-orientation: vertical`, as Relay's doors do). Arrow
   * keys, the folder popover, the menus and the peek follow it.
   */
  switcherOrientation: SwitcherOrientation;
  /**
   * The status line states its details: this device's node id, the jump
   * under way, the call's link paths (`--hub-status-detail: full`, as
   * Relay's status line does); else the network state only.
   */
  statusDetail: boolean;
}

export const DEFAULT_OPT_INS: ShellOptIns = {
  labelsFrom: null,
  iconsOnly: false,
  switcherOrientation: "horizontal",
  statusDetail: false,
};

/** A vertical system navigation shows its labels from this width (px), unless the experience
 * names a width of its own (`--hub-sysnav-labels-from`). */
export const SYSNAV_LABELS_FROM = 1600;

/** Whether a system navigation is icons with label tooltips at `width` px (pure). */
export function isCompactNav(width: number, optIns: ShellOptIns): boolean {
  return optIns.iconsOnly || width < (optIns.labelsFrom ?? SYSNAV_LABELS_FROM);
}

/** The opt-ins from the shell root's computed style (`read` returns a property's trimmed value). */
export function readShellOptIns(read: (property: string) => string): ShellOptIns {
  const from = Number.parseInt(read("--hub-sysnav-labels-from"), 10);
  return {
    labelsFrom: Number.isFinite(from) && from > 0 ? from : null,
    iconsOnly: read("--hub-sysnav-icons-only") === "1",
    switcherOrientation: read("--hub-switcher-orientation") === "vertical" ? "vertical" : "horizontal",
    statusDetail: read("--hub-status-detail") === "full",
  };
}

/** Whether two opt-in sets say the same. */
export function sameOptIns(a: ShellOptIns, b: ShellOptIns): boolean {
  return (
    a.labelsFrom === b.labelsFrom &&
    a.iconsOnly === b.iconsOnly &&
    a.switcherOrientation === b.switcherOrientation &&
    a.statusDetail === b.statusDetail
  );
}

/**
 * What the shell measured about its own box (container width classes of
 * design-system 9.8), for the parts whose behaviour, not only their look,
 * changes with width: tooltips on icon-only navigation, the docked or
 * overlay context column, the nav drawer; and the experience's opt-ins.
 */
export interface ShellMetrics extends ShellOptIns {
  width: WidthClass;
  short: boolean;
  /** A vertical system navigation shows icons with label tooltips: below 1600 px, or below
   * `labelsFrom` where the experience names one. */
  compactNav: boolean;
  /** Below 900 px: the nav column is a drawer. */
  drawer: boolean;
}

/**
 * The context column may dock while the stage keeps at least this much (design-system 9.8, px),
 * unless the experience names its own floor (`--hub-context-stage-min`, as Horizon does: its
 * ornament track would otherwise keep the column from docking anywhere below 1440 px).
 */
export const STAGE_MIN_WITH_CONTEXT = 640;

/**
 * Whether the context column docks: always from 1440 px, never below 1280,
 * and in between only while the stage keeps `stageMin` px. `stage` is the stage's
 * measured width, which already leaves out the nav column, gutters, gaps and
 * any track a pack's layout adds; while the column is not docked, the width
 * it would take (`context`: its last docked width, the user's resize
 * included) and the `gap` before it come off too.
 * A theme's explicit standardDock opt-in also allows the standard band,
 * under the same measured floor; compact/narrow and the default stay unchanged.
 */
export function shouldDockContext(
  size: WidthClass,
  stage: number,
  docked: boolean,
  context: number,
  gap: number,
  stageMin: number,
  standardDock = false,
): boolean {
  if (size === "full" || size === "ultra") return true;
  if (size !== "wide" && !(standardDock && size === "standard")) return false;
  return (docked ? stage : stage - context - gap) >= stageMin;
}

const WIDE_METRICS: ShellMetrics = {
  ...DEFAULT_OPT_INS,
  width: "full",
  short: false,
  compactNav: false,
  drawer: false,
};

export const ShellMetricsContext = createContext<ShellMetrics>(WIDE_METRICS);

export function useShellMetrics(): ShellMetrics {
  return useContext(ShellMetricsContext);
}

/** The nav drawer below 900 px (design-system 9.8). */
export interface ShellDrawer {
  open: boolean;
  /** `focus: "voice"` moves focus to the voice panel once the drawer is open (the compact voice chip). */
  setOpen(open: boolean, focus?: "voice"): void;
}

export const ShellDrawerContext = createContext<ShellDrawer>({ open: false, setOpen: () => undefined });

export function useShellDrawer(): ShellDrawer {
  return useContext(ShellDrawerContext);
}

/** The shell's host elements; `null` outside a shell. */
export interface RegionHosts {
  /** A feature's mobile appbar identity, kept inside its React context. */
  mobilePrimary?: HTMLElement;
  /** The phone app bar's cover: a picture behind the whole bar (a channel's cover). */
  mobileCover?: HTMLElement;
  /** The phone app bar's page tools, before its end button (a page's own action, as Add person). */
  mobileTools?: HTMLElement;
  /** Mobile shell: feature-owned channel search in the app bar. */
  mobileSearch?: HTMLElement;
  /** Mobile shell: existing header actions above the context content. */
  mobileActions?: HTMLElement;
  navHeader: HTMLElement;
  nav: HTMLElement;
  stageHeader: HTMLElement;
  stageNotice: HTMLElement;
  context: HTMLElement;
}

export const RegionHostsContext = createContext<RegionHosts | null>(null);

/** Actual regional boxes for transient scene parking; no route-slot or stored shape change. */
export interface ScenePlacement {
  stage: RefObject<HTMLDivElement | null>;
  navHeader: RefObject<HTMLDivElement | null>;
  nav: RefObject<HTMLDivElement | null>;
}

export const ScenePlacementContext = createContext<ScenePlacement | null>(null);

interface SlotRegistration {
  id: string;
  label: string;
  /** The user-written name inside `label`, if any (a channel's, a person's). */
  userText?: string;
  /** The shell's own panel, shown only where the route has none (the network panel, #138). */
  fallback?: boolean;
  /** The column's state until the user chooses one (a voice room starts closed). */
  defaultShown?: boolean;
}

interface SlotState {
  nav: readonly SlotRegistration[];
  context: readonly SlotRegistration[];
}

let state: SlotState = { nav: [], context: [] };
const listeners = new Set<() => void>();

function update(next: SlotState) {
  state = next;
  for (const listener of listeners) listener();
}

function register(kind: keyof SlotState, entry: SlotRegistration): () => void {
  update({ ...state, [kind]: [...state[kind].filter((item) => item.id !== entry.id), entry] });
  return () => update({ ...state, [kind]: state[kind].filter((item) => item.id !== entry.id) });
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

const EMPTY: readonly SlotRegistration[] = [];

// ---------------------------------------------------------------------------
// The context column, for routes: its mode and visibility, shown or hidden
// without the stage header's toggle, and suspended while a route says so.

/** Where the context column is: none (no route renders a ContextSlot), docked, or an overlay sheet. */
export type ContextColumnMode = "none" | "docked" | "overlay";

export interface ContextColumnControl {
  mode: ContextColumnMode;
  /** On screen now: docked and not hidden, or the overlay open; never while suspended. */
  shown: boolean;
  /** A route suspends the column (`useSuspendContextColumn`): hidden, the user's choice kept. */
  suspended: boolean;
  /** Shows the column: undocks nothing, reopens a hidden docked column or opens the overlay. */
  reveal(): void;
  /** Hides the column as the toggle does (the docked column stays hidden until revealed). */
  hide(): void;
}

export const ContextColumnContext = createContext<ContextColumnControl>({
  mode: "none",
  shown: false,
  suspended: false,
  reveal: () => undefined,
  hide: () => undefined,
});

/** The context column's mode and visibility, and the calls that show or hide it (no toggle press). */
export function useContextColumn(): ContextColumnControl {
  return useContext(ContextColumnContext);
}

let suspensions = 0;
const suspensionListeners = new Set<() => void>();

function setSuspensions(next: number) {
  suspensions = next;
  for (const listener of suspensionListeners) listener();
}

/**
 * Suspends the context column while `active` holds (a voice stage, a full
 * width view): it hides without changing what the user chose, and comes back
 * as it was when the last suspension ends.
 */
export function useSuspendContextColumn(active: boolean): void {
  useLayoutEffect(() => {
    if (!active) return undefined;
    setSuspensions(suspensions + 1);
    return () => setSuspensions(suspensions - 1);
  }, [active]);
}

/** Whether any route suspends the context column (the shell's side of `useSuspendContextColumn`). */
export function useContextColumnSuspended(): boolean {
  return useSyncExternalStore(
    (listener) => {
      suspensionListeners.add(listener);
      return () => suspensionListeners.delete(listener);
    },
    () => suspensions > 0,
    () => false,
  );
}

let ownContextToggles = 0;
const ownContextToggleListeners = new Set<() => void>();

function setOwnContextToggles(next: number) {
  ownContextToggles = next;
  for (const listener of ownContextToggleListeners) listener();
}

/**
 * Declares that the route on the stage draws its own control for the context column -- the Space
 * room header's people icon. The shell's title-bar toggle is then hidden, its slot kept (no header
 * icon moves), so exactly one control is visible at a time. Hidden scenes' effects pause, so only
 * the scene on screen declares this.
 */
export function useOwnContextToggle(active = true): void {
  useLayoutEffect(() => {
    if (!active) return undefined;
    setOwnContextToggles(ownContextToggles + 1);
    return () => setOwnContextToggles(ownContextToggles - 1);
  }, [active]);
}

/** Whether the route on the stage draws its own control for the context column. */
export function useContextToggleOwned(): boolean {
  return useSyncExternalStore(
    (listener) => {
      ownContextToggleListeners.add(listener);
      return () => ownContextToggleListeners.delete(listener);
    },
    () => ownContextToggles > 0,
    () => false,
  );
}

let navCollapses = 0;
const navCollapseListeners = new Set<() => void>();

function setNavCollapses(next: number) {
  navCollapses = next;
  for (const listener of navCollapseListeners) listener();
}

/**
 * Hides the docked nav column while `active` holds, for a route with a collapse toggle of its own
 * (Workspaces' left column, test 0.0.1 #19). The narrow-window drawer is not affected.
 */
export function useCollapseNavColumn(active: boolean): void {
  useLayoutEffect(() => {
    if (!active) return undefined;
    setNavCollapses(navCollapses + 1);
    return () => setNavCollapses(navCollapses - 1);
  }, [active]);
}

/** Whether a route has collapsed the nav column (the shell's side of `useCollapseNavColumn`). */
export function useNavColumnCollapsed(): boolean {
  return useSyncExternalStore(
    (listener) => {
      navCollapseListeners.add(listener);
      return () => navCollapseListeners.delete(listener);
    },
    () => navCollapses > 0,
    () => false,
  );
}

/**
 * Marks `root` with `data-nav-collapsed` while a route has collapsed the nav column (and `docked`
 * holds), straight on the element: the shell's frame does not re-render when the column folds.
 */
export function useNavCollapsedMark(root: RefObject<HTMLElement | null>, docked: boolean): void {
  useLayoutEffect(() => {
    const element = root.current;
    if (element === null) return undefined;
    const mark = () => element.toggleAttribute("data-nav-collapsed", docked && navCollapses > 0);
    mark();
    navCollapseListeners.add(mark);
    return () => {
      navCollapseListeners.delete(mark);
      element.removeAttribute("data-nav-collapsed");
    };
  }, [root, docked]);
}

/** The user-written name inside the newest mounted slot of `kind`'s label, or null. */
export function useSlotUserText(kind: keyof SlotState): string | null {
  const entries = useSyncExternalStore(
    subscribe,
    () => state[kind],
    () => EMPTY,
  );
  return entries.at(-1)?.userText ?? null;
}

/** The newest mounted slot of `kind`: its label, or null when none is mounted. */
export function useSlotLabel(kind: keyof SlotState): string | null {
  const entries = useSyncExternalStore(
    subscribe,
    () => state[kind],
    () => EMPTY,
  );
  return entries.at(-1)?.label ?? null;
}

/**
 * The newest mounted slot of `kind`'s default visibility, or null when the slot does not name
 * one. A user's own show/hide choice outranks it in the shell.
 */
export function useSlotDefaultShown(kind: keyof SlotState): boolean | null {
  const entries = useSyncExternalStore(
    subscribe,
    () => state[kind],
    () => EMPTY,
  );
  return entries.at(-1)?.defaultShown ?? null;
}

/** Whether the route on the stage renders a context column of its own (not the shell's fallback). */
export function useRouteContextPresent(): boolean {
  return useSyncExternalStore(
    subscribe,
    () => state.context.some((entry) => entry.fallback !== true),
    () => false,
  );
}

function useRegistration(
  kind: keyof SlotState, label: string, active: boolean, userText?: string, fallback?: boolean,
  defaultShown?: boolean,
) {
  const id = useId();
  useLayoutEffect(() => {
    if (!active) return undefined;
    return register(kind, { id, label, userText, fallback, defaultShown });
  }, [active, defaultShown, id, kind, label, userText, fallback]);
}

/**
 * The route's navigation in the nav column (`label` names the column's
 * landmark); `header` goes to the column's header, above the content.
 */
export function NavSlot({ label, header, children }: { label: string; header?: ReactNode; children?: ReactNode }) {
  const hosts = useContext(RegionHostsContext);
  useRegistration("nav", label, hosts !== null);
  if (hosts === null) {
    return (
      <>
        {header}
        {children}
      </>
    );
  }
  return (
    <>
      {header !== undefined && createPortal(header, hosts.navHeader)}
      {createPortal(children, hosts.nav)}
    </>
  );
}

/** The route's title and actions at the top of the stage. */
export function StageHeaderSlot({ children }: { children?: ReactNode }) {
  const hosts = useContext(RegionHostsContext);
  const hosted = hosts !== null;
  useLayoutEffect(() => {
    if (!hosted) return undefined;
    setStageHeaderCount(stageHeaderCount + 1);
    return () => setStageHeaderCount(stageHeaderCount - 1);
  }, [hosted]);
  if (hosts === null) return <>{children}</>;
  return createPortal(children, hosts.stageHeader);
}

// How many stage headers the routes render now (THEME2): a route with none (Home, an empty
// Spaces screen) leaves the stage header empty, and the stage then collapses that strip instead
// of showing a bar that holds only the context toggle.
let stageHeaderCount = 0;
const stageHeaderListeners = new Set<() => void>();

function setStageHeaderCount(next: number) {
  stageHeaderCount = next;
  for (const listener of stageHeaderListeners) listener();
}

/** Whether a route renders a `StageHeaderSlot` now. */
export function useStageHeaderPresent(): boolean {
  return useSyncExternalStore(
    (listener) => {
      stageHeaderListeners.add(listener);
      return () => stageHeaderListeners.delete(listener);
    },
    () => stageHeaderCount > 0,
    () => false,
  );
}

/**
 * The stage's notice slot (design-system 8.1, 10.1): one line between the
 * stage header and the content, for a degraded-state Callout with Retry. A
 * route that can show notices declares it with `useStageNotices`, so the
 * slot's height is reserved before a notice appears and nothing shifts.
 */
export function StageNoticeSlot({ children }: { children?: ReactNode }) {
  const hosts = useContext(RegionHostsContext);
  if (hosts === null) return <>{children}</>;
  return createPortal(children, hosts.stageNotice);
}

/**
 * Content for the context column; `title` names it, with the user-written name inside it, if any,
 * as `titleName` (drawn as typed where a look capitalises the title). The column's width comes
 * from the experience and the responsive rules only, never from this content.
 */
export function ContextSlot({ title, titleName, children, present = true, fallback, defaultShown = true }: {
  title: string; titleName?: string; children?: ReactNode; present?: boolean;
  /** The shell's own panel, for a route with none (`useRouteContextPresent`). */
  fallback?: boolean;
  /**
   * Whether the column starts shown on this route when the user has not chosen yet. A voice
   * room passes false: joining a call never opens the sidebar by itself.
   */
  defaultShown?: boolean;
}) {
  const hosts = useContext(RegionHostsContext);
  useRegistration("context", title, hosts !== null && present, titleName, fallback, defaultShown);
  // A retained physical presentation must never declare a logical column.
  if (hosts === null) return present ? <>{children}</> : null;
  return createPortal(children, hosts.context);
}
