// The experience switch (design-system 2.10): changing look is a short
// crossfade, and it never stutters because nothing expensive happens while it
// plays.
//
//   1. Await the target styles and layout kit, keeping the current screen.
//      Optional preparation (at most 1500 ms): art, fonts and registered
//      preparation (textures, artworks).
//   2. Freeze: floating layers close, ambient loops pause, the input shield
//      takes the pointer. Nothing changes on <html> for this.
//   3. Swap inside a View Transition: `flushSync(apply)` changes the classes;
//      the old look stays one snapshot meanwhile. A window that renders no
//      frames applies at once (`windowRendersFrames`), and a transition that
//      stalls is skipped (`stallWatch.ts`); a slow machine is neither.
//   4. Crossfade the root snapshots: opacity only, on the compositor, 240 ms.
//      Nothing sweeps across the window and nothing moves (UI polish pass,
//      2026-10-22). Reduced motion swaps at once.
//   5. Settle: the shield goes, ambient resumes, every committed switch is
//      announced ("Relay applied").
//
// The pointer or keyboard focus on a card or a palette row warms the pack it
// would switch to (`warmExperience`), so a click finds the kits and faces
// loaded.
//
// A request carries only what it changes (a patch) and reads the store's
// document when it applies, so concurrent changes are never overwritten.
// Requests queue by the picker model's rules (newest wins, an equal look
// plays no transition); gates (a modal open, a portal running) hold a request
// before Freeze; cancelling (leaving the picker, a rollback) drops every
// request that does not commit, and a cancelled request never applies.
// Raw animation durations are allowed in this module (plan 6.6).

import { flushSync } from "react-dom";
import { createStore } from "zustand/vanilla";

import type { AppearanceDocument, PickerChoice } from "../../state/appearance/appearanceSchema";
import {
  appearanceStore,
  currentDocument,
  type AppearancePatch,
} from "../../state/appearance/appearanceStore";
import {
  DEFAULT_ENV,
  appliedAppearanceStore,
  applyAppearanceToDocument,
  effectiveEqual,
  readAppearanceEnv,
  resolveEffective,
  type AppearanceEnv,
  type EffectiveAppearance,
} from "./applyAppearance";
import {
  PREPARE_LIMIT_MS,
  reduceSwitchQueue,
  type SwitchQueueRequest,
  type SwitchQueueState,
  type SwitchQueueStep,
} from "./experiencePickerModel";
import type { ExperienceId, LookId } from "./experiences";
import { FEATURES } from "./featureSupport";
import {
  FONT_SAMPLE, isPackEssentialsReady, loadPackEssentials, loadPackKits, packFonts,
} from "./packRegistry";
import { watchStall } from "./stallWatch";
import type { EffectsWorker, TextureCache } from "./themePack";
import { syncAnatomy } from "../ui/anatomy";

export interface SwitchOptions {
  /** Commit the change (and write it) instead of previewing it. */
  commit?: boolean;
  /** The control that asked; it shows the busy state past 300 ms of preparation. */
  trigger?: HTMLElement;
}

/**
 * Something that takes part in every switch (P1C closes floating layers, P1D
 * pauses ambient loops and prepares textures). Each hook runs guarded: a
 * throwing participant is reported in development and never stops a switch.
 */
export interface SwitchParticipant {
  prepare?(look: LookId, signal: AbortSignal): Promise<void>;
  freeze?(): void;
  settle?(): void;
}

/**
 * Holds switches while true (a modal dialog open, a Space portal running). A
 * gate notifies its subscribers whenever `blocked()` may have changed, and
 * stays registered (or notifies) until it stops blocking; unregistering a
 * gate also wakes every waiting switch.
 */
export interface SwitchGate {
  blocked(): boolean;
  subscribe(listener: () => void): () => void;
}

export type SwitchPhase = "idle" | "preparing" | "animating";

export interface SwitchStatus {
  phase: SwitchPhase;
  /** The look being switched to. */
  target: LookId | null;
  trigger: HTMLElement | null;
}

/** Read by the picker to show the busy state on the triggering card. */
export const switchStatusStore = createStore<SwitchStatus>()(() => ({
  phase: "idle",
  target: null,
  trigger: null,
}));

/** Step 4: the old and the new look crossfade over this long. */
const CROSSFADE_MS = 240;
/**
 * How long a view transition may show no sign of a frame while the main
 * thread stays free (see `stallWatch.ts`). A window that renders no frames
 * (WebView2 behind other windows) never reaches `ready`, and until the
 * transition ends every hit test lands on the root, so it is skipped then. It
 * is a bound on silence, never on work: a long update callback, or a busy
 * frame after it, does not count.
 */
export const VIEW_TRANSITION_BOUND_MS = 2_000;
/** What the bound grants once `ready` came: the crossfade, with slack. */
const ANIMATION_GRACE_MS = 600;
/** An unfocused window has this long to show one animation frame before the switch applies at once. */
export const FRAME_PROBE_MS = 300;

type Mode = "preview" | "commit" | "choice" | "none";

interface SwitchRequest extends SwitchQueueRequest {
  readonly patch: AppearancePatch;
  mode: Mode;
  readonly trigger: HTMLElement | null;
  readonly controller: AbortController;
  cancelled: boolean;
  applied: boolean;
  /** A commit reached the store; `writeStore` writes a commit once. */
  stored: boolean;
  failed: boolean;
  readonly finished: Promise<void>;
  resolve(): void;
  reject(error: unknown): void;
  /** Called by a cancel: the running transition skips itself. */
  onCancel: (() => void) | null;
}

const participants = new Set<SwitchParticipant>();
const gates = new Set<SwitchGate>();
let accentServices: { worker: EffectsWorker; textures: TextureCache } | null = null;
let announce: ((look: LookId) => void) | null = null;
/** The environment the next apply resolves against (the provider owns it). */
let environment: AppearanceEnv = typeof window === "undefined" ? DEFAULT_ENV : readAppearanceEnv(window);
let queue: SwitchQueueState<SwitchRequest> = { running: null, pending: null };
/** A request that would start but a gate holds; a newer request replaces it. */
let held: { request: SwitchRequest; unsubscribe: () => void } | null = null;
/** The running request while it waits, prepared, for a gate before Freeze. */
let waitingForGates: SwitchRequest | null = null;
/** The environment or store changed while requests were queued: re-apply after them. */
let reapplyPending = false;
/** Everything waiting for the gates: woken by any gate, a gate's (un)registration, and a cancel. */
const gateWaiters = new Set<() => void>();

function notifyGateWaiters(): void {
  for (const waiter of [...gateWaiters]) waiter();
}

export function registerSwitchParticipant(participant: SwitchParticipant): () => void {
  participants.add(participant);
  return () => participants.delete(participant);
}

export function registerSwitchGate(gate: SwitchGate): () => void {
  gates.add(gate);
  const unsubscribe = gate.subscribe(notifyGateWaiters);
  return () => {
    unsubscribe();
    gates.delete(gate);
    notifyGateWaiters();
  };
}

/** The effects worker and texture cache a picker card's accent draws with (P1D registers them). */
export function setSwitchAccentServices(services: { worker: EffectsWorker; textures: TextureCache } | null): void {
  accentServices = services;
}

export function getSwitchAccentServices(): { worker: EffectsWorker; textures: TextureCache } | null {
  return accentServices;
}

export function setSwitchAnnouncer(next: ((look: LookId) => void) | null): void {
  announce = next;
}

export function getAppearanceEnv(): AppearanceEnv {
  return environment;
}

export function setAppearanceEnv(next: AppearanceEnv): void {
  environment = next;
}

export function switchBlocked(): boolean {
  for (const gate of gates) if (gate.blocked()) return true;
  return false;
}

/** Calls `listener` whenever a gate may have changed, including gates registered later. */
export function subscribeSwitchGates(listener: () => void): () => void {
  gateWaiters.add(listener);
  return () => gateWaiters.delete(listener);
}

// ---------------------------------------------------------------------------
// Requests.

function report(error: unknown): void {
  if (import.meta.env.DEV) console.error("[hub] experience switch", error);
}

/** Runs one hook of every participant, each guarded. */
function eachParticipant(hook: "freeze" | "settle"): void {
  for (const participant of participants) {
    try {
      participant[hook]?.();
    } catch (error) {
      report(error);
    }
  }
}

/** The document a request puts on screen: the store's current document with its patch. */
function documentFor(request: SwitchRequest): AppearanceDocument {
  return { ...currentDocument(appearanceStore.getState()), ...request.patch };
}

function appliedEffective(): EffectiveAppearance {
  return appliedAppearanceStore.getState().effective;
}

function createRequest(patch: AppearancePatch, mode: Mode, options: SwitchOptions = {}): SwitchRequest {
  let resolve: () => void = () => undefined;
  let reject: (error: unknown) => void = () => undefined;
  const finished = new Promise<void>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  // A fire-and-forget switch is still reported by the shared failure surface.
  void finished.catch(ignore);
  const request: SwitchRequest = {
    patch,
    mode,
    trigger: options.trigger ?? null,
    controller: new AbortController(),
    cancelled: false,
    applied: false,
    stored: false,
    failed: false,
    finished,
    resolve,
    reject,
    onCancel: null,
    get look() {
      return resolveEffective(documentFor(request), environment).look;
    },
    get commit() {
      return request.mode === "commit" || request.mode === "choice";
    },
  };
  return request;
}

/** The fields of `next` that differ from the store's document now. */
function patchFrom(next: AppearanceDocument): AppearancePatch {
  const current = currentDocument(appearanceStore.getState());
  const patch: AppearancePatch = {};
  for (const key of Object.keys(next) as Array<keyof AppearanceDocument>) {
    if (key === "version") continue;
    if (JSON.stringify(next[key]) !== JSON.stringify(current[key])) Object.assign(patch, { [key]: next[key] });
  }
  return patch;
}

/** The fields of a patch whose values differ from the store's document now. */
function changedFields(patch: AppearancePatch): AppearancePatch {
  const current = currentDocument(appearanceStore.getState());
  const changed: AppearancePatch = {};
  for (const key of Object.keys(patch) as Array<keyof AppearancePatch>) {
    if (JSON.stringify(patch[key]) !== JSON.stringify(current[key])) Object.assign(changed, { [key]: patch[key] });
  }
  return changed;
}

function writeStore(request: SwitchRequest): void {
  if (request.mode === "none" || request.stored) return;
  if (request.commit) request.stored = true;
  if (request.mode === "choice") {
    const { selection, schemePreference } = request.patch;
    if (selection !== undefined && schemePreference !== undefined) {
      appearanceStore.getState().commitChoice({ selection, schemePreference });
    }
    return;
  }
  const store = appearanceStore.getState();
  // A preview of what is already stored is dropped (rule 3): no preview appears.
  const changed = changedFields(request.patch);
  if (Object.keys(changed).length > 0) store.previewPatch(changed);
  if (request.mode === "commit") {
    store.commitPreview();
    const committed = appearanceStore.getState().committed;
    appearanceStore.getState().pick({
      selection: committed.selection, schemePreference: committed.schemePreference,
    });
  }
}

/** Puts the request on screen first, then in the store, so store listeners see it applied. Idempotent. */
function applyRequest(request: SwitchRequest): void {
  if (request.cancelled || request.applied) return;
  const next = documentFor(request);
  if (!isPackEssentialsReady(resolveEffective(next, environment).experience)) {
    request.failed = true;
    throw new Error("Experience assets are not ready");
  }
  request.applied = true;
  reapplyPending = false;
  applyAppearanceToDocument(next, environment);
  writeStore(request);
}

function cancelRequest(request: SwitchRequest): void {
  // A re-apply that never reached the screen is owed again once the queue empties.
  if (request.mode === "none" && !request.applied) reapplyPending = true;
  request.cancelled = true;
  request.controller.abort();
  request.onCancel?.();
  notifyGateWaiters();
}

/** Completes a request; a commit that reached the screen is announced. */
function finish(request: SwitchRequest): void {
  if (request.commit && request.applied && !request.cancelled) announce?.(appliedEffective().look);
  request.resolve();
}

/** A queued request replaced by a newer one: a commit still reaches the store. */
function drop(request: SwitchRequest): void {
  if (request.commit && !request.applied && !request.cancelled &&
    isPackEssentialsReady(resolveEffective(documentFor(request), environment).experience)) {
    writeStore(request);
  }
  else cancelRequest(request);
  request.resolve();
}

function releaseHeld(): void {
  if (held === null) return;
  const { request, unsubscribe } = held;
  unsubscribe();
  held = null;
  queue = { running: null, pending: queue.pending };
  drop(request);
}

function applyStep(step: SwitchQueueStep<SwitchRequest>): void {
  queue = step.state;
  if (step.dropped !== null) drop(step.dropped);
  if (step.instant !== null) {
    if (isPackEssentialsReady(resolveEffective(documentFor(step.instant), environment).experience)) {
      applyRequest(step.instant);
      finish(step.instant);
    } else {
      queue = { running: step.instant, pending: queue.pending };
      startWhenClear(step.instant);
    }
  }
  if (step.start !== null) startWhenClear(step.start);
}

function enqueue(request: SwitchRequest): void {
  if (held !== null && !held.request.commit) releaseHeld();
  applyStep(reduceSwitchQueue(queue, { type: "request", request }, appliedEffective().look));
  // Newest wins: a prepared request still waiting for a gate gives way.
  if (waitingForGates !== null && queue.pending === request && !waitingForGates.commit) {
    cancelRequest(waitingForGates);
  }
}

/** Runs a started request now, or once every gate is clear; no polling. */
function startWhenClear(request: SwitchRequest): void {
  if (!switchBlocked()) {
    void run(request).catch(report);
    return;
  }
  // A modal can delay the swap, but it need not delay fetching the selected pack.
  const target = resolveEffective(documentFor(request), environment);
  if (target.experience !== appliedEffective().experience) warmExperience(target.experience);
  const unsubscribe = subscribeSwitchGates(() => {
    if (switchBlocked() || held === null || held.request !== request) return;
    held.unsubscribe();
    held = null;
    void run(request).catch(report);
  });
  held = { request, unsubscribe };
}

/** Re-applies a deferred environment or store change once the queue is empty. */
function drainReapply(): void {
  if (queue.running === null && queue.pending === null && held === null && reapplyPending) {
    reapplyPending = false;
    enqueue(createRequest({}, "none"));
  }
}

function settled(request: SwitchRequest): void {
  finish(request);
  applyStep(reduceSwitchQueue(queue, { type: "settled" }, appliedEffective().look));
  drainReapply();
}

/** True when the request makes exactly the changes of `patch` (it may make others too). */
function carries(request: SwitchRequest, patch: AppearancePatch): boolean {
  return (Object.keys(patch) as Array<keyof AppearancePatch>).every(
    (key) => JSON.stringify(request.patch[key]) === JSON.stringify(patch[key]),
  );
}

function hasCommitInFlight(): boolean {
  return [held?.request ?? null, queue.running, queue.pending].some(
    (request) => request !== null && request.commit && !request.cancelled,
  );
}

// ---------------------------------------------------------------------------
// Public entry points.

/**
 * Switches to `next` with the switch transition when its effective look
 * differs from the one on screen; otherwise applies it at once. `next` may
 * be a whole document (only the fields that differ from the store's
 * document now are applied) or a patch. Resolves at Settle, or when the
 * request is replaced or cancelled.
 */
export function switchLook(next: AppearanceDocument | AppearancePatch, options: SwitchOptions = {}): Promise<void> {
  const patch = "version" in next ? patchFrom(next) : next;
  const request = createRequest(patch, options.commit === true ? "commit" : "preview", options);
  enqueue(request);
  return request.finished;
}

/** Keeps a picked look without committing unrelated rendering previews in Settings. */
export function commitPickedLook(choice: PickerChoice, options: SwitchOptions = {}): Promise<void> {
  const request = createRequest(choice, "choice", options);
  enqueue(request);
  return request.finished;
}

/**
 * Commits a change the picker already stored with `pick()`: a queued or
 * running request for the same change becomes the committing one (so no
 * stray preview follows it; one already on screen as a preview is stored at
 * once), every other uncommitted request is cancelled,
 * and without a matching request a committing switch is started.
 */
export function commitSwitch(patch: AppearancePatch, options: SwitchOptions = {}): Promise<void> {
  // Only the newest surviving request may carry the commit: an older one
  // would let a newer pending commit apply after it (newest wins, rule 3).
  // A held request is always queue.running.
  const newest = [queue.running, queue.pending]
    .filter((request): request is SwitchRequest => request !== null && !request.cancelled)
    .at(-1);
  if (newest !== undefined && carries(newest, patch)) {
    newest.mode = "commit";
    // Already on screen as a preview: its next store write never comes, so the commit lands now.
    if (newest.applied) writeStore(newest);
    cancelSwitches();
    return newest.finished;
  }
  cancelSwitches();
  return switchLook(patch, { ...options, commit: true });
}

/**
 * Cancels every request that does not commit: a held or pending one is
 * dropped, a running one stops preparing and settles without applying.
 */
export function cancelSwitches(): void {
  cancelUncommitted();
  drainReapply();
}

function cancelUncommitted(): void {
  if (held !== null && !held.request.commit) {
    const request = held.request;
    held.unsubscribe();
    held = null;
    queue = { running: null, pending: queue.pending };
    cancelRequest(request);
    request.resolve();
  }
  const step = reduceSwitchQueue(queue, { type: "leave" }, appliedEffective().look);
  queue = step.state;
  for (const request of step.cancel) {
    cancelRequest(request);
    if (request !== queue.running) request.resolve();
  }
}

/**
 * Re-shows the store's document against the current environment: at once
 * when idle (with the transition if the look changed), or after the queued
 * requests have settled (they read the store and environment when they apply).
 */
export function reapplyAppearance(): Promise<void> {
  if (queue.running !== null || queue.pending !== null || held !== null) {
    reapplyPending = true;
    return Promise.resolve();
  }
  const request = createRequest({}, "none");
  enqueue(request);
  return request.finished;
}

/** Re-applies the store's document against a new environment (a Windows scheme flip). */
export function switchForEnvironment(next: AppearanceEnv): Promise<void> {
  environment = next;
  return reapplyAppearance();
}

/**
 * Rolls an uncommitted preview back without a transition (design-system
 * 10.12.3.1 rule 5), also while a preview switch is still preparing: every
 * uncommitted request is cancelled first. A commit in flight carries on.
 */
export function rollbackInstantly(): void {
  cancelUncommitted();
  const { committed, preview } = appearanceStore.getState();
  if (!hasCommitInFlight() && !effectiveEqual(resolveEffective(committed, environment), appliedEffective())) {
    if (isPackEssentialsReady(resolveEffective(committed, environment).experience)) {
      applyAppearanceToDocument(committed, environment);
    } else {
      reapplyPending = true;
    }
  }
  if (preview !== null) appearanceStore.getState().rollbackPreview();
  drainReapply();
}

// ---------------------------------------------------------------------------
// The transition.

function transitionRoot(): HTMLElement {
  return document.getElementById("hub-layer-transition") ?? document.body;
}

function isHidden(): boolean {
  return document.visibilityState === "hidden";
}

function abortable(signal: AbortSignal): Promise<"aborted"> {
  return new Promise((resolve) => {
    if (signal.aborted) resolve("aborted");
    else signal.addEventListener("abort", () => resolve("aborted"), { once: true });
  });
}

let loadFailure: ((look: LookId) => void) | null = null;

export function setSwitchLoadFailure(handler: ((look: LookId) => void) | null): void {
  loadFailure = handler;
}

/** Re-check after every await: a gate, OS change or another document can retarget the request. */
async function ensureRequestReady(request: SwitchRequest): Promise<boolean> {
  while (!request.cancelled) {
    const target = resolveEffective(documentFor(request), environment);
    if (isPackEssentialsReady(target.experience)) return true;
    const ready = loadPackEssentials(target.experience).then(() => "ready" as const, (error) => {
      request.failed = true;
      throw error;
    });
    const result = await Promise.race([ready, abortable(request.controller.signal)]);
    if (result === "aborted") return false;
  }
  return false;
}

async function applyReadyRequest(request: SwitchRequest, afterApply?: () => void): Promise<void> {
  while (!request.cancelled && !request.applied) {
    if (!await ensureRequestReady(request)) return;
    // The resolved promise itself yielded; the environment may have changed in that microtask.
    if (!isPackEssentialsReady(resolveEffective(documentFor(request), environment).experience)) continue;
    // Token transitions (a button's colour or edge shadow) must not start while the
    // whole look is swapped; the swap itself is the view transition's crossfade.
    const restoreTransitions = suppressTokenTransitions();
    try {
      flushSync(() => {
        applyRequest(request);
        afterApply?.();
      });
    } finally {
      // Force a style pass now, while the attribute still applies, so the swap's new
      // tokens are committed under `transition: none`. Then keep the attribute through
      // one full rendered frame: removing it in the swap's own task let the browser
      // coalesce both updates, and a single rAF removal could still land before any
      // style pass had seen it. Deleting it after that frame changes no transitioning
      // value, so no colour or shadow transition starts.
      void getComputedStyle(document.documentElement).color;
      window.requestAnimationFrame(() => window.requestAnimationFrame(restoreTransitions));
    }
  }
}

/**
 * Loads what the switch waits for: the pack's kits, its fonts and every
 * participant's preparation, for at most `PREPARE_LIMIT_MS` (a cancel stops it
 * too). A late preparation costs nothing but the wait: the switch still plays.
 */
async function prepare(request: SwitchRequest, target: EffectiveAppearance): Promise<void> {
  // Participants see a prepare-only signal: aborted by a real cancel or by
  // the 1500 ms limit. The request's own signal means only a cancel.
  const preparation = new AbortController();
  const cancelPreparation = () => preparation.abort();
  request.controller.signal.addEventListener("abort", cancelPreparation, { once: true });
  const signal = preparation.signal;
  const work = (async (): Promise<void> => {
    const loading = loadPackKits(target.experience);
    const fonts = packFonts(target.experience).map((font) => document.fonts.load(font, FONT_SAMPLE));
    const shared = [...participants].map(async (participant) => {
      try {
        await participant.prepare?.(target.look, signal);
      } catch (error) {
        report(error);
      }
    });
    await Promise.all([loading, ...fonts, ...shared]);
  })();
  let limit = 0;
  const timeout = new Promise<"late">((resolve) => {
    limit = window.setTimeout(() => resolve("late"), PREPARE_LIMIT_MS);
  });
  try {
    const result = await Promise.race([work, timeout, abortable(request.controller.signal)]);
    if (result === "late" || result === "aborted") preparation.abort();
  } catch (error) {
    report(error);
  } finally {
    window.clearTimeout(limit);
    request.controller.signal.removeEventListener("abort", cancelPreparation);
  }
}

/** Resolves once every gate is clear or the request is cancelled. */
function gatesClear(request: SwitchRequest): Promise<void> {
  return new Promise((resolve) => {
    const check = () => {
      if (switchBlocked() && !request.cancelled) return;
      unsubscribe();
      resolve();
    };
    const unsubscribe = subscribeSwitchGates(check);
    check();
  });
}

function mountShield(): HTMLElement {
  const shield = document.createElement("div");
  shield.dataset.scope = "switch";
  shield.dataset.part = "shield";
  syncAnatomy(shield);
  shield.setAttribute("aria-hidden", "true");
  Object.assign(shield.style, {
    position: "fixed",
    inset: "0",
    zIndex: "var(--hub-layer-transition)",
    pointerEvents: "auto",
    visibility: "hidden",
  });
  transitionRoot().append(shield);
  return shield;
}

function tokenValue(name: string, fallback: string): string {
  const value = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
  return value === "" ? fallback : value;
}

/** Step 4 on the pseudo-elements: the old look fades out as the new one fades in. */
function crossfadeRoot(): void {
  const root = document.documentElement;
  const easing = tokenValue("--hub-ease-standard", "ease-out");
  const timing = { duration: CROSSFADE_MS, easing, fill: "both" } as const;
  root.animate({ opacity: [1, 0] }, { ...timing, pseudoElement: "::view-transition-old(root)" });
  root.animate({ opacity: [0, 1] }, { ...timing, pseudoElement: "::view-transition-new(root)" });
}

const ignore = () => undefined;

/**
 * Loads what a switch to `experience` waits for, ahead of the request: the
 * pointer or the keyboard focus is on the card or the palette row that would
 * switch to it. Kits and faces are small and stay loaded, as packs always do;
 * nothing else is kept, so warming every look under the pointer keeps no look
 * resident.
 */
export async function warmExperience(experience: ExperienceId): Promise<void> {
  await Promise.allSettled([
    loadPackEssentials(experience),
    loadPackKits(experience),
    ...packFonts(experience).map(font => document.fonts.load(font, FONT_SAMPLE)),
  ]);
}

/**
 * Performance marks of the switch, left in every build for the motion check
 * (plan 6.4): the capture-frame budget of design-system 2.10 step 3 is the
 * time from `hub:switch:start` to `hub:switch:ready`, which is marked in the
 * first frame of the pseudo-element animations. `instant` says why a switch
 * applied without a transition (`reduced` motion, `hidden`, `unfocused`, or
 * `stalled` once the watch skipped it).
 */
export const SWITCH_MARKS = {
  start: "hub:switch:start",
  ready: "hub:switch:ready",
  settled: "hub:switch:settled",
  instant: "hub:switch:instant",
} as const;

function clearSwitchMarks(): void {
  for (const name of Object.values(SWITCH_MARKS)) performance.clearMarks(name);
}

/**
 * Whether this window presents frames, so a view transition can reach
 * `ready`. A hidden one never does; a focused one does. An unfocused one may
 * not (a WebView2 window behind other windows reports itself visible and is
 * not composited), so it has to show one animation frame within
 * `FRAME_PROBE_MS`.
 */
function windowRendersFrames(): Promise<boolean> {
  if (isHidden()) return Promise.resolve(false);
  if (document.hasFocus()) return Promise.resolve(true);
  return new Promise((resolve) => {
    const timer = window.setTimeout(() => resolve(false), FRAME_PROBE_MS);
    window.requestAnimationFrame(() => {
      window.clearTimeout(timer);
      resolve(true);
    });
  });
}

/**
 * Holds every CSS transition still while the token swap is applied
 * (design-system 2.10). A token-driving transition (a button's colour or edge
 * shadow) would otherwise start across the screen inside the swap, which the
 * compositor cannot run; motion.mjs reports it as a compositing fallback. The
 * class changes nothing else, and removing it starts no transition because no
 * transitional value changed while it was set.
 */
function suppressTokenTransitions(): () => void {
  const root = document.documentElement;
  root.dataset.hubSwitching = "";
  return () => {
    delete root.dataset.hubSwitching;
  };
}

async function transitionTo(request: SwitchRequest, looks: { from: LookId; to: LookId }): Promise<void> {
  let transition: ViewTransition | null = null;
  let applyError: unknown = null;
  const apply = async () => {
    if (request.cancelled) {
      transition?.skipTransition();
      return;
    }
    if (request.applied) return;
    try {
      await applyReadyRequest(request);
    } catch (error) {
      applyError = error;
      throw error;
    }
  };
  if (!FEATURES.viewTransitions) {
    await fallbackSwap(apply);
    return;
  }
  clearSwitchMarks();
  // A window that renders no frames would stall a transition, so the change
  // applies at once there.
  const rendering = await windowRendersFrames();
  if (request.cancelled) return;
  if (!rendering) {
    performance.mark(SWITCH_MARKS.instant, { detail: { ...looks, reason: isHidden() ? "hidden" : "unfocused" } });
    await apply();
    return;
  }
  performance.mark(SWITCH_MARKS.start, { detail: looks });
  // The bound is on silence, never on work: it counts only while the main
  // thread is free, and the callback's own time is granted to the frame after it.
  const watch = watchStall(VIEW_TRANSITION_BOUND_MS, () => {
    performance.mark(SWITCH_MARKS.instant, { detail: { ...looks, reason: "stalled" } });
    transition?.skipTransition();
  });
  const started = document.startViewTransition(async () => {
    const entered = performance.now();
    try {
      await apply();
    } finally {
      watch.progress(performance.now() - entered);
    }
  });
  transition = started;
  request.onCancel = () => started.skipTransition();
  try {
    started.finished.catch(ignore);
    started.updateCallbackDone.catch(ignore);
    try {
      await started.ready;
    } catch {
      // Skipped (a hidden document, a throwing apply, a cancel, a stall): let
      // the queued callback run first, then make sure the change is on screen
      // exactly once (a cancelled request applies nothing).
      await started.updateCallbackDone.catch(ignore);
      if (applyError !== null) throw applyError;
      await apply();
      return;
    }
    watch.progress(ANIMATION_GRACE_MS);
    window.requestAnimationFrame(() => performance.mark(SWITCH_MARKS.ready));
    crossfadeRoot();
    await started.finished.catch(ignore);
  } finally {
    watch.stop();
    request.onCancel = null;
  }
}

/** Without View Transitions: the classes swap under a scrim fade of the crossfade's length. */
async function fallbackSwap(apply: () => Promise<void>): Promise<void> {
  const scrim = document.createElement("div");
  scrim.setAttribute("aria-hidden", "true");
  Object.assign(scrim.style, {
    position: "fixed",
    inset: "0",
    zIndex: "var(--hub-layer-transition)",
    pointerEvents: "none",
    background: tokenValue("--hub-bg-window", "Canvas"),
    opacity: "0",
  });
  transitionRoot().append(scrim);
  try {
    const half = CROSSFADE_MS / 2;
    await scrim.animate({ opacity: [0, 1] }, { duration: half, fill: "forwards" }).finished.catch(ignore);
    await apply();
    await scrim.animate({ opacity: [1, 0] }, { duration: half, fill: "forwards" }).finished.catch(ignore);
  } finally {
    scrim.remove();
  }
}

async function run(request: SwitchRequest): Promise<void> {
  let shield: HTMLElement | null = null;
  let frozen = false;
  try {
    if (request.cancelled) return;
    let target = resolveEffective(documentFor(request), environment);
    switchStatusStore.setState({ phase: "preparing", target: target.look, trigger: request.trigger });
    // Cold shortcuts have no hover lead time. Start the independent imports
    // alongside the stylesheet instead of waiting for its load event. Prepare
    // shares these promises and still rechecks the target after OS changes.
    if (target.experience !== appliedEffective().experience && !isHidden()) {
      void loadPackKits(target.experience).catch(ignore);
    }
    if (!await ensureRequestReady(request)) return;
    target = resolveEffective(documentFor(request), environment);
    if (isHidden() || effectiveEqual(target, appliedEffective())) {
      await applyReadyRequest(request);
      return;
    }
    switchStatusStore.setState({ phase: "preparing", target: target.look, trigger: request.trigger });
    shield = mountShield();
    await prepare(request, target);
    if (request.cancelled) return;

    // A modal opened during Prepare: hold, prepared, until the gates clear.
    if (switchBlocked()) {
      switchStatusStore.setState({ phase: "idle", target: null, trigger: null });
      waitingForGates = request;
      await gatesClear(request);
      waitingForGates = null;
      if (request.cancelled) return;
    }

    // The store and the environment may have changed meanwhile.
    if (!await ensureRequestReady(request)) return;
    target = resolveEffective(documentFor(request), environment);
    if (isHidden() || effectiveEqual(target, appliedEffective())) {
      await applyReadyRequest(request);
      return;
    }
    // Reduced motion swaps at once.
    if (target.motion === "reduced") {
      performance.mark(SWITCH_MARKS.instant, {
        detail: { from: appliedEffective().look, to: target.look, reason: "reduced" },
      });
      await applyReadyRequest(request);
      return;
    }

    // Step 2: freeze.
    switchStatusStore.setState({ phase: "animating", target: target.look, trigger: request.trigger });
    frozen = true;
    eachParticipant("freeze");
    shield.style.visibility = "visible";
    await transitionTo(request, { from: appliedEffective().look, to: target.look });
  } catch (error) {
    report(error);
    if (request.failed && !request.cancelled) {
      request.reject(error);
      loadFailure?.(resolveEffective(documentFor(request), environment).look);
    }
  } finally {
    // Step 5: settle, whatever happened above.
    waitingForGates = null;
    shield?.remove();
    switchStatusStore.setState({ phase: "idle", target: null, trigger: null });
    if (frozen) {
      eachParticipant("settle");
      performance.mark(SWITCH_MARKS.settled);
    }
    // A commit is never lost: whatever failed above (a failed load rejects instead), it
    // reaches the store, and the screen at once or through the re-apply owed once it settles.
    if (request.commit && !request.applied && !request.cancelled && !request.failed) {
      if (isPackEssentialsReady(resolveEffective(documentFor(request), environment).experience)) {
        applyRequest(request);
      } else {
        writeStore(request);
        reapplyPending = true;
      }
    }
    settled(request);
  }
}
