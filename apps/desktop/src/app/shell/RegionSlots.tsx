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
} from "react";
import { createPortal } from "react-dom";

import type { WidthClass } from "../../shared/theme/breakpoints";

/**
 * What the shell measured about its own box (container width classes of
 * design-system 9.8), for the parts whose behaviour, not only their look,
 * changes with width: tooltips on icon-only navigation, the docked or
 * overlay context column, the nav drawer.
 */
export interface ShellMetrics {
  width: WidthClass;
  short: boolean;
  /**
   * System navigation shows icons with label tooltips: below 1600 px, unless
   * the experience opts into labels (`--hub-sysnav-labels: always` on the
   * shell root, as Relay's tabs do).
   */
  compactNav: boolean;
  /** Below 900 px: the nav column is a drawer. */
  drawer: boolean;
}

/** The context column may dock while the stage keeps at least this much (design-system 9.8, px). */
export const STAGE_MIN_WITH_CONTEXT = 640;

/**
 * Whether the context column docks: always from 1440 px, never below 1280,
 * and in between only while the stage keeps 640 px. `stage` is the stage's
 * measured width, which already leaves out the nav column, gutters, gaps and
 * any track a pack's layout adds; while the column is not docked, the width
 * it would take (`context`: its last docked width, the user's resize
 * included) and the `gap` before it come off too.
 */
export function shouldDockContext(
  size: WidthClass,
  stage: number,
  docked: boolean,
  context: number,
  gap: number,
): boolean {
  if (size === "full" || size === "ultra") return true;
  if (size !== "wide") return false;
  return (docked ? stage : stage - context - gap) >= STAGE_MIN_WITH_CONTEXT;
}

const WIDE_METRICS: ShellMetrics = { width: "full", short: false, compactNav: false, drawer: false };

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
  navHeader: HTMLElement;
  nav: HTMLElement;
  stageHeader: HTMLElement;
  stageNotice: HTMLElement;
  context: HTMLElement;
}

export const RegionHostsContext = createContext<RegionHosts | null>(null);

interface SlotRegistration {
  id: string;
  label: string;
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

/** The newest mounted slot of `kind`: its label, or null when none is mounted. */
export function useSlotLabel(kind: keyof SlotState): string | null {
  const entries = useSyncExternalStore(
    subscribe,
    () => state[kind],
    () => EMPTY,
  );
  return entries.at(-1)?.label ?? null;
}

function useRegistration(kind: keyof SlotState, label: string, active: boolean) {
  const id = useId();
  useLayoutEffect(() => {
    if (!active) return undefined;
    return register(kind, { id, label });
  }, [active, id, kind, label]);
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
  if (hosts === null) return <>{children}</>;
  return createPortal(children, hosts.stageHeader);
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
 * Content for the context column; `title` names it. The column's width comes
 * from the experience and the responsive rules only, never from this content.
 */
export function ContextSlot({ title, children }: { title: string; children?: ReactNode }) {
  const hosts = useContext(RegionHostsContext);
  useRegistration("context", title, hosts !== null);
  if (hosts === null) return <>{children}</>;
  return createPortal(children, hosts.context);
}
