// Portal state and registrations (design-system 5.3.1 and 5.3.2): the phase
// as script-visible state, the elements `PortalHost` mounts, the region parts
// P2A registers, and the pure rules for queueing and choosing a variant.

import { createStore } from "zustand/vanilla";

import type { AppearancePortals } from "../../../state/appearance/appearanceSchema";
import type { PortalKind } from "../../theme/themePack";
import type { PortalRegionElements, PortalState, PortalVariant } from "./types";

/** The containers `PortalHost` renders in the transition root, in stacking order. */
export interface PortalHostElements {
  shield: HTMLElement;
  root: HTMLElement;
  keep: HTMLElement;
}

export interface PortalStoreState extends PortalState {
  /** The live footer's rectangle measured at Prepare, in zoomed CSS px; the mirror sits there. */
  footer: DOMRect | null;
  host: PortalHostElements | null;
}

export const IDLE_PORTAL_STATE: PortalState = {
  phase: "idle",
  kind: null,
  variant: null,
  arrivalKey: null,
  queued: false,
};

export const portalStore = createStore<PortalStoreState>()(() => ({
  ...IDLE_PORTAL_STATE,
  footer: null,
  host: null,
}));

let regions: PortalRegionElements | null = null;

/** P2A registers the region parts and the live footer once the shell is mounted (null clears). */
export function setPortalRegions(next: PortalRegionElements | null): void {
  regions = next;
}

export function getPortalRegions(): PortalRegionElements | null {
  return regions;
}

export function setPortalHost(host: PortalHostElements | null): void {
  portalStore.setState({ host });
}

// ---------------------------------------------------------------------------
// Variants (design-system 5.3.6).

/** A portal that settled less than this long ago makes the next travel quick. */
export const RAPID_TRAVEL_MS = 2_500;

export interface VariantInput {
  kind: PortalKind;
  portals: AppearancePortals;
  reducedMotion: boolean;
  /** The window is hidden or minimised: the switch is instant. */
  hidden: boolean;
  /** Time since the last portal settled, or null when none has. */
  sinceSettledMs: number | null;
  /** The request waited behind another portal (it starts quick after Settle). */
  queued: boolean;
}

export function choosePortalVariant(input: VariantInput): PortalVariant {
  if (input.hidden) return "instant";
  if (input.reducedMotion || input.portals === "off") return "crossfade";
  if (input.kind === "peer" || input.kind === "handoff") return "full";
  const rapid = input.sinceSettledMs !== null && input.sinceSettledMs < RAPID_TRAVEL_MS;
  if (input.kind === "space-quick" || input.portals === "quick" || input.queued || rapid) return "quick";
  return "full";
}

// ---------------------------------------------------------------------------
// The queue (design-system 5.3.2 Interruptions): one portal runs; a later
// request waits and only the newest one is kept; a request for the running
// destination is dropped.

export interface QueuedTravel {
  readonly arrivalKey: string;
}

export interface PortalQueue<J extends QueuedTravel> {
  running: J | null;
  pending: J | null;
}

export type PortalQueueEvent<J extends QueuedTravel> = { type: "request"; job: J } | { type: "settled" };

export interface PortalQueueStep<J extends QueuedTravel> {
  queue: PortalQueue<J>;
  /** Start this job now. */
  start: J | null;
  /** Jobs that were replaced or duplicate the running one; they never run. */
  dropped: J[];
}

export function reducePortalQueue<J extends QueuedTravel>(
  queue: PortalQueue<J>,
  event: PortalQueueEvent<J>,
): PortalQueueStep<J> {
  if (event.type === "request") {
    const { job } = event;
    if (queue.running === null) return { queue: { running: job, pending: null }, start: job, dropped: [] };
    const replaced = queue.pending === null ? [] : [queue.pending];
    if (job.arrivalKey === queue.running.arrivalKey) {
      return { queue: { running: queue.running, pending: null }, start: null, dropped: [...replaced, job] };
    }
    return { queue: { running: queue.running, pending: job }, start: null, dropped: replaced };
  }
  if (queue.pending === null) return { queue: { running: null, pending: null }, start: null, dropped: [] };
  return { queue: { running: queue.pending, pending: null }, start: queue.pending, dropped: [] };
}
