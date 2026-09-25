// The experience switch (design-system 2.10): changing look is a portal of its
// own, and it never stutters because nothing expensive happens while it
// animates.
//
//   1. Prepare (up to 300 ms, then busy, then at 1500 ms give up the
//      flourish): the target pack's kits, its fonts, registered preparation
//      (textures, artworks) and the pack's switch accent.
//   2. Freeze: floating layers close, ambient loops pause, the input shield
//      takes the pointer. Nothing changes on <html> for this.
//   3. Swap inside a View Transition: `flushSync(apply)` changes the classes
//      and mounts the accent; the old look stays one snapshot meanwhile.
//   4. Animate the root snapshots and the accent's children: transform and
//      opacity only, on the compositor, with one start time.
//   5. Settle: shield and accent go, ambient resumes, every committed switch
//      is announced ("Relay applied").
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

import type { AppearanceDocument } from "../../state/appearance/appearanceSchema";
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
  PREPARE_BUSY_MS,
  PREPARE_LIMIT_MS,
  reduceSwitchQueue,
  type SwitchQueueRequest,
  type SwitchQueueState,
  type SwitchQueueStep,
} from "./experiencePickerModel";
import type { LookId } from "./experiences";
import { FEATURES } from "./featureSupport";
import { FONT_SAMPLE, loadPackKits, packFonts } from "./packRegistry";
import type { EffectsWorker, SwitchAccent, TextureCache } from "./themePack";

export interface SwitchOptions {
  /** Where the switch grows from (the trigger's rectangle); the window centre by default. */
  origin?: DOMRect;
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

/** Holds switches while true (a modal dialog open, a Space portal running). */
export interface SwitchGate {
  blocked(): boolean;
  subscribe(listener: () => void): () => void;
}

export type SwitchPhase = "idle" | "preparing" | "busy" | "animating";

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

// Timings of design-system 2.10, step 4.
const OLD_FADE_MS = 320;
const OLD_SCALE_MS = 420;
const OLD_SCALE_TO = 1.035;
const NEW_FADE_DELAY_MS = 80;
const NEW_FADE_MS = 360;
const NEW_SCALE_FROM = 0.985;
const ACCENT_MS = 560;
/** Reduced motion and the prepare-timeout path: a plain crossfade. */
const PLAIN_FADE_MS = 160;

type Mode = "preview" | "commit" | "none";

interface SwitchRequest extends SwitchQueueRequest {
  readonly patch: AppearancePatch;
  mode: Mode;
  readonly origin: DOMRect | null;
  readonly trigger: HTMLElement | null;
  readonly controller: AbortController;
  cancelled: boolean;
  applied: boolean;
  readonly finished: Promise<void>;
  resolve(): void;
}

/** A pack accent whose dispose runs once and that is never mounted after it. */
interface GuardedAccent {
  readonly accent: SwitchAccent;
  disposed: boolean;
  dispose(): void;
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

export function registerSwitchParticipant(participant: SwitchParticipant): () => void {
  participants.add(participant);
  return () => participants.delete(participant);
}

export function registerSwitchGate(gate: SwitchGate): () => void {
  gates.add(gate);
  return () => gates.delete(gate);
}

/** The effects worker and texture cache the pack accents draw with (P1D registers them). */
export function setSwitchAccentServices(services: { worker: EffectsWorker; textures: TextureCache } | null): void {
  accentServices = services;
}

export function getSwitchAccentServices(): { worker: EffectsWorker; textures: TextureCache } | null {
  return accentServices;
}

export function setSwitchAnnouncer(next: ((look: LookId) => void) | null): void {
  announce = next;
}

/**
 * Announces "{look} applied" (design-system 10.12.3.1 rule 7). Every commit
 * through this module announces itself; flows that commit through the store's
 * `pick()` without a switch (Keep changes, Continue) call this.
 */
export function announceApplied(look: LookId): void {
  announce?.(look);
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

export function subscribeSwitchGates(listener: () => void): () => void {
  const unsubscribes = [...gates].map((gate) => gate.subscribe(listener));
  return () => unsubscribes.forEach((unsubscribe) => unsubscribe());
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
  const finished = new Promise<void>((done) => {
    resolve = done;
  });
  const request: SwitchRequest = {
    patch,
    mode,
    origin: options.origin ?? null,
    trigger: options.trigger ?? null,
    controller: new AbortController(),
    cancelled: false,
    applied: false,
    finished,
    resolve,
    get look() {
      return resolveEffective(documentFor(request), environment).look;
    },
    get commit() {
      return request.mode === "commit";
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

function writeStore(request: SwitchRequest): void {
  if (request.mode === "none") return;
  const store = appearanceStore.getState();
  if (Object.keys(request.patch).length > 0) store.previewPatch(request.patch);
  if (request.mode === "commit") store.commitPreview();
}

/** Puts the request on screen first, then in the store, so store listeners see it applied. Idempotent. */
function applyRequest(request: SwitchRequest): void {
  if (request.cancelled || request.applied) return;
  request.applied = true;
  reapplyPending = false;
  applyAppearanceToDocument(documentFor(request), environment);
  writeStore(request);
}

function cancelRequest(request: SwitchRequest): void {
  request.cancelled = true;
  request.controller.abort();
}

/** Completes a request; a commit that reached the screen is announced. */
function finish(request: SwitchRequest): void {
  if (request.mode === "commit" && request.applied && !request.cancelled) announce?.(appliedEffective().look);
  request.resolve();
}

/** A queued request replaced by a newer one: a commit still reaches the store. */
function drop(request: SwitchRequest): void {
  if (request.mode === "commit" && !request.applied && !request.cancelled) writeStore(request);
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
    applyRequest(step.instant);
    finish(step.instant);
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
  const unsubscribe = subscribeSwitchGates(() => {
    if (switchBlocked() || held === null || held.request !== request) return;
    held.unsubscribe();
    held = null;
    void run(request).catch(report);
  });
  held = { request, unsubscribe };
}

function settled(request: SwitchRequest): void {
  finish(request);
  applyStep(reduceSwitchQueue(queue, { type: "settled" }, appliedEffective().look));
  if (queue.running === null && queue.pending === null && held === null && reapplyPending) {
    reapplyPending = false;
    enqueue(createRequest({}, "none"));
  }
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

/**
 * Commits a change the picker already stored with `pick()`: a queued or
 * running request for the same change becomes the committing one (so no
 * stray preview follows it), every other uncommitted request is cancelled,
 * and without a matching request a committing switch is started.
 */
export function commitSwitch(patch: AppearancePatch, options: SwitchOptions = {}): Promise<void> {
  const matching = [held?.request ?? null, queue.running, queue.pending].find(
    (request): request is SwitchRequest => request !== null && !request.cancelled && carries(request, patch),
  );
  if (matching !== undefined) matching.mode = "commit";
  cancelSwitches();
  return matching?.finished ?? switchLook(patch, { ...options, commit: true });
}

/**
 * Cancels every request that does not commit: a held or pending one is
 * dropped, a running one stops preparing and settles without applying.
 */
export function cancelSwitches(): void {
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
 * Applies a document at once, with no transition, after cancelling every
 * uncommitted request (the provider's first apply).
 */
export function applyInstantly(next: AppearanceDocument, mode: Mode = "none"): void {
  cancelSwitches();
  applyAppearanceToDocument(next, environment);
  if (mode === "none") return;
  const store = appearanceStore.getState();
  const { version: _version, ...patch } = next;
  store.previewPatch(patch);
  if (mode === "commit") store.commitPreview();
}

/**
 * Rolls an uncommitted preview back without a transition (design-system
 * 10.12.3.1 rule 5), also while a preview switch is still preparing: every
 * uncommitted request is cancelled first. A commit in flight carries on.
 */
export function rollbackInstantly(): void {
  cancelSwitches();
  const { committed, preview } = appearanceStore.getState();
  if (!hasCommitInFlight() && !effectiveEqual(resolveEffective(committed, environment), appliedEffective())) {
    applyAppearanceToDocument(committed, environment);
  }
  if (preview !== null) appearanceStore.getState().rollbackPreview();
}

// ---------------------------------------------------------------------------
// The transition.

interface Prepared {
  /** False when preparation passed its 1500 ms limit. */
  inTime: boolean;
  accent: GuardedAccent | null;
}

function guard(accent: SwitchAccent): GuardedAccent {
  const guarded: GuardedAccent = {
    accent,
    disposed: false,
    dispose() {
      if (guarded.disposed) return;
      guarded.disposed = true;
      accent.dispose();
    },
  };
  return guarded;
}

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

async function prepare(request: SwitchRequest, target: EffectiveAppearance): Promise<Prepared> {
  const signal = request.controller.signal;
  const work = (async (): Promise<GuardedAccent | null> => {
    const kits = await loadPackKits(target.experience);
    const fonts = packFonts(target.experience).map((font) => document.fonts.load(font, FONT_SAMPLE));
    const shared = [...participants].map(async (participant) => {
      try {
        await participant.prepare?.(target.look, signal);
      } catch (error) {
        report(error);
      }
    });
    await Promise.all([...fonts, ...shared]);
    if (accentServices === null || target.motion === "reduced" || signal.aborted) return null;
    return guard(
      await kits.portals.switchAccent({
        root: transitionRoot(),
        origin: request.origin,
        look: target.look,
        viewport: { w: window.innerWidth, h: window.innerHeight, dpr: target.dpr },
        worker: accentServices.worker,
        textures: accentServices.textures,
      }),
    );
  })();
  let limit = 0;
  const timeout = new Promise<"late">((resolve) => {
    limit = window.setTimeout(() => resolve("late"), PREPARE_LIMIT_MS);
  });
  const busy = window.setTimeout(() => {
    switchStatusStore.setState({ phase: "busy" });
  }, PREPARE_BUSY_MS);
  try {
    const result = await Promise.race([work, timeout, abortable(signal)]);
    if (result === "late" || result === "aborted") {
      request.controller.abort();
      void work.then((accent) => accent?.dispose(), () => undefined);
      return { inTime: result !== "late", accent: null };
    }
    return { inTime: true, accent: result };
  } catch (error) {
    report(error);
    return { inTime: true, accent: null };
  } finally {
    window.clearTimeout(limit);
    window.clearTimeout(busy);
  }
}

/** Resolves once every gate is clear or the request is cancelled. */
function gatesClear(request: SwitchRequest): Promise<void> {
  return new Promise((resolve) => {
    const check = () => {
      if (switchBlocked() && !request.cancelled) return;
      unsubscribe();
      request.controller.signal.removeEventListener("abort", check);
      resolve();
    };
    const unsubscribe = subscribeSwitchGates(check);
    request.controller.signal.addEventListener("abort", check);
    check();
  });
}

function mountShield(): HTMLElement {
  const shield = document.createElement("div");
  shield.dataset.scope = "switch";
  shield.dataset.part = "shield";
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

function timeValue(name: string, fallback: number): number {
  const value = tokenValue(name, "");
  const parsed = Number.parseFloat(value);
  if (!Number.isFinite(parsed)) return fallback;
  return value.endsWith("ms") ? parsed : parsed * 1_000;
}

/**
 * A scale about the trigger's centre, folded into one transform so the
 * effect stays compositable (a transform-origin keyframe would keep it on
 * the main thread).
 */
function scaleAbout(origin: DOMRect | null, scale: number): string {
  if (origin === null) return `scale(${scale})`;
  const x = origin.left + origin.width / 2 - window.innerWidth / 2;
  const y = origin.top + origin.height / 2 - window.innerHeight / 2;
  return `translate(${x}px, ${y}px) scale(${scale}) translate(${-x}px, ${-y}px)`;
}

/** Step 4 on the pseudo-elements; the first animation carries the shared start time. */
function animateRoot(origin: DOMRect | null, plain: boolean): Animation[] {
  const root = document.documentElement;
  const old = "::view-transition-old(root)";
  const neu = "::view-transition-new(root)";
  if (plain) {
    return [
      root.animate({ opacity: [1, 0] }, { duration: PLAIN_FADE_MS, fill: "forwards", pseudoElement: old }),
      root.animate({ opacity: [0, 1] }, { duration: PLAIN_FADE_MS, fill: "both", pseudoElement: neu }),
    ];
  }
  const easeIn = tokenValue("--hub-ease-in", "ease-in");
  const standard = tokenValue("--hub-ease-standard", "ease-out");
  const spring = FEATURES.linearEasing ? tokenValue("--hub-ease-spring", standard) : standard;
  const springMs = timeValue("--hub-motion-spring", 520);
  return [
    root.animate({ opacity: [1, 0] }, { duration: OLD_FADE_MS, easing: easeIn, fill: "forwards", pseudoElement: old }),
    root.animate(
      { transform: [scaleAbout(origin, 1), scaleAbout(origin, OLD_SCALE_TO)] },
      { duration: OLD_SCALE_MS, easing: standard, fill: "forwards", pseudoElement: old },
    ),
    root.animate(
      { opacity: [0, 1] },
      { delay: NEW_FADE_DELAY_MS, duration: NEW_FADE_MS, easing: standard, fill: "both", pseudoElement: neu },
    ),
    root.animate(
      { transform: [scaleAbout(origin, NEW_SCALE_FROM), scaleAbout(origin, 1)] },
      { duration: springMs, easing: spring, fill: "both", pseudoElement: neu },
    ),
  ];
}

function mountAccent(accent: GuardedAccent): void {
  if (accent.disposed) return;
  Object.assign(accent.accent.element.style, {
    position: "fixed",
    inset: "0",
    pointerEvents: "none",
    viewTransitionName: "hub-switch-accent",
  });
  transitionRoot().append(accent.accent.element);
}

const ignore = () => undefined;

/**
 * Performance marks of the animated path, left in every build for the motion
 * check (plan 6.4): the capture-frame budget of design-system 2.10 step 3 is
 * the time from `hub:switch:start` to `hub:switch:ready`, which is marked in
 * the first frame of the pseudo-element animations.
 */
export const SWITCH_MARKS = {
  start: "hub:switch:start",
  ready: "hub:switch:ready",
  settled: "hub:switch:settled",
} as const;

function clearSwitchMarks(): void {
  for (const name of Object.values(SWITCH_MARKS)) performance.clearMarks(name);
}

async function transitionTo(
  request: SwitchRequest,
  accent: GuardedAccent | null,
  plain: boolean,
  looks: { from: LookId; to: LookId },
): Promise<void> {
  const apply = () => {
    if (request.cancelled || request.applied) return;
    applyRequest(request);
    if (accent !== null) mountAccent(accent);
  };
  if (!FEATURES.viewTransitions) {
    await fallbackSwap(apply);
    return;
  }
  clearSwitchMarks();
  performance.mark(SWITCH_MARKS.start, { detail: looks });
  const transition = document.startViewTransition(() => flushSync(apply));
  transition.finished.catch(ignore);
  transition.updateCallbackDone.catch(ignore);
  try {
    await transition.ready;
  } catch {
    // Skipped (a hidden document, a throwing apply): let the queued callback
    // run first, then make sure the change is on screen exactly once.
    await transition.updateCallbackDone.catch(ignore);
    apply();
    return;
  }
  window.requestAnimationFrame(() => performance.mark(SWITCH_MARKS.ready));
  const animations = animateRoot(request.origin, plain);
  if (accent !== null && !accent.disposed) {
    const accentAnimations = accent.accent.play();
    const keepAlive = document.documentElement.animate(
      { opacity: [1, 1] },
      { duration: ACCENT_MS, pseudoElement: "::view-transition-group(hub-switch-accent)" },
    );
    await animations[0].ready;
    const start = animations[0].startTime;
    for (const animation of [...accentAnimations, keepAlive]) animation.startTime = start;
  }
  await transition.finished.catch(ignore);
}

/** Without View Transitions: the classes swap under a 160 ms scrim fade. */
async function fallbackSwap(apply: () => void): Promise<void> {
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
    const half = PLAIN_FADE_MS / 2;
    await scrim.animate({ opacity: [0, 1] }, { duration: half, fill: "forwards" }).finished;
    flushSync(apply);
    await scrim.animate({ opacity: [1, 0] }, { duration: half, fill: "forwards" }).finished;
  } finally {
    scrim.remove();
  }
}

async function run(request: SwitchRequest): Promise<void> {
  let shield: HTMLElement | null = null;
  let accent: GuardedAccent | null = null;
  let frozen = false;
  try {
    if (request.cancelled) return;
    let target = resolveEffective(documentFor(request), environment);
    if (isHidden() || effectiveEqual(target, appliedEffective())) {
      applyRequest(request);
      return;
    }
    switchStatusStore.setState({ phase: "preparing", target: target.look, trigger: request.trigger });
    shield = mountShield();
    const prepared = await prepare(request, target);
    accent = prepared.accent;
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
    target = resolveEffective(documentFor(request), environment);
    if (isHidden() || effectiveEqual(target, appliedEffective())) {
      applyRequest(request);
      return;
    }
    const plain = !prepared.inTime || target.motion === "reduced";
    if (plain) {
      accent?.dispose();
      accent = null;
    }

    // Step 2: freeze.
    switchStatusStore.setState({ phase: "animating", target: target.look, trigger: request.trigger });
    frozen = true;
    eachParticipant("freeze");
    shield.style.visibility = "visible";
    await transitionTo(request, accent, plain, { from: appliedEffective().look, to: target.look });
  } finally {
    // Step 5: settle, whatever happened above.
    waitingForGates = null;
    accent?.dispose();
    shield?.remove();
    switchStatusStore.setState({ phase: "idle", target: null, trigger: null });
    if (frozen) {
      eachParticipant("settle");
      performance.mark(SWITCH_MARKS.settled);
    }
    settled(request);
  }
}
