// The portal engine (design-system 5.3.1 and 5.3.2). It owns the sequence,
// so no director calls `navigate()` or starts phase B itself:
//
//   Prepare  director.prepare(req, ctx) into a container of its own: layers
//            built hidden, textures ready (from pointer intent ahead of
//            time, or at travel; Commit waits at most 150 ms in all, then
//            plays the quick variant, then the crossfade).
//   Commit   floating layers close, the input shield takes the pointer,
//            ambient loops pause, the chosen preparation's layers are shown
//            and promoted, and prepared.cover() starts phase A with one
//            start time; the engine's first-frame time is phase A's clock.
//   Cover    when cover() resolves (coverAt): req.navigate() inside
//            startTransition, the one sanctioned commit inside a portal.
//   Reveal   at max(revealAt, arrival) on phase A's clock, arrival waiting
//            at most 700 ms past revealAt: prepared.reveal() starts phase B.
//   Settle   in idle time after phase B's last frame. The engine's own
//            clean-up runs first and unconditionally (animations, layers,
//            shield and keep, ambient hold, world loops, log); only then do
//            the world slots swap (when the place changed) and the director
//            dispose, each guarded, so a throwing pack never leaves the
//            shield up.
//
// One portal runs at a time; a later request waits (only the newest is
// kept) and starts quick after Settle. A portal waits for a running
// experience switch, and a switch waits for a portal past that point
// (design-system 2.10). A hidden window finishes every animation at once and
// settles without waiting for frames; a throwing or overrunning director
// aborts to a 200 ms fade. The phase is exposed to script only
// (`portalStore`): nothing changes on `<html>` or the shell root.
// Raw animation durations are allowed in this module (plan 6.6).

import { startTransition } from "react";

import type { AppearancePortals } from "../../../state/appearance/appearanceSchema";
import { placesEqual } from "../../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../theme/applyAppearance";
import { portalPreparationKey } from "./portalPreparationKey";
import type { ExperienceId, LookId } from "../../theme/experiences";
import {
  registerSwitchGate,
  registerSwitchParticipant,
  setSwitchAccentServices,
  switchStatusStore,
} from "../../theme/experienceSwitch";
import { getThemePack, loadPackKits } from "../../theme/packRegistry";
import {
  INSTANT_DIRECTOR,
  type PortalContext,
  type PortalDirector,
  type PortalKit,
  type PortalRequest,
  type PreparedPortal,
  type RegionTarget,
} from "../../theme/themePack";
import { holdAmbient } from "../motion/ambientPolicy";
import { choreograph, type LayerAnimation } from "../motion/choreograph";
import { beginPortalLog, takePortalFreeze, type PortalLogHandle } from "../motion/frameLogger";
import { createCrossfadeDirector } from "./crossfadeDirector";
import { effects } from "./effectsClient";
import { createPeerDirector } from "./peerPortal";
import {
  IDLE_PORTAL_STATE,
  choosePortalVariant,
  getPortalRegions,
  portalStore,
  reducePortalQueue,
  type PortalQueue,
} from "./portalStore";
import { textures } from "./textureCache";
import { PORTAL_LAYER_ATTRIBUTE, type PortalVariant } from "./types";
import { getPortalWorld } from "./worldSlots";
import { syncAnatomy } from "../anatomy";

/** Commit waits at most this long for an unfinished Prepare, in all (design-system 5.3.2). */
export const PREPARE_WAIT_MS = 150;
/** Phase B starts at most this long after `revealAt` without an arrival. */
export const ARRIVAL_LIMIT_MS = 700;
/** The fade-in after a director throws or overruns. */
export const ABORT_FADE_MS = 200;
/** A phase that has not ended this long after its nominal end aborts (a hung director or worker). */
export const PHASE_OVERRUN_MS = 1_000;
/** Settle runs in idle time, at the latest this long after phase B's last frame. */
const SETTLE_IDLE_TIMEOUT_MS = 100;
/** A review freeze waits at most this many frames for phase B's animations to appear. */
export const FREEZE_REVEAL_FRAMES = 60;
/** ...and takes them as complete once this many frames in a row added none. */
export const FREEZE_QUIET_FRAMES = 2;

/** Something that takes part in every portal (P1C closes floating layers). */
export interface PortalParticipant {
  supersede?(): void;
  freeze?(): void;
  settle?(): void;
}

export interface PortalSettings {
  look: LookId;
  experience: ExperienceId;
  portals: AppearancePortals;
  reducedMotion: boolean;
}

/** The clocks, DOM and services the engine runs on (the browser's, or fakes in tests). */
export interface PortalEngineHost {
  now(): number;
  /**
   * The time for log marks, on the same clock as `frame()`: the document
   * timeline, so a mark taken during a frame never reads later than that
   * frame's own time.
   */
  markTime(): number;
  /**
   * Resolves in the next frame with its document timeline time, or at once
   * while the document is (or becomes) hidden, where no frames come.
   */
  frame(): Promise<number>;
  delay(ms: number): Promise<void>;
  idle(): Promise<void>;
  hidden(): boolean;
  onHidden(listener: () => void): () => void;
  /** Optional live viewport change signal; Horizon settles a sampled cohort before its layout becomes stale. */
  onViewportChange?(listener: () => void): () => void;
  startTransition(callback: () => void): void;
  /** The request with its rectangles in zoomed CSS px (design-system 8.8). */
  request(req: PortalRequest): PortalRequest;
  settings(): PortalSettings;
  kit(experience: ExperienceId): Promise<PortalKit>;
  /** The context of a portal measured now, or null when no `PortalHost` is mounted. */
  context(settings: PortalSettings): PortalContext | null;
  /** A new, empty container for one preparation's layers, appended to `root`. */
  container(root: HTMLElement): HTMLElement;
  /** The shield `PortalHost` mounted. */
  chrome(): { shield: HTMLElement } | null;
  switchIdle(): boolean;
  onSwitchIdle(listener: () => void): () => void;
  report(error: unknown): void;
}

export interface TravelOptions {
  /** Plays this director instead of the pack's (review and motion-check hooks). */
  director?: PortalDirector;
}

export interface PortalEngine {
  /** Travels with a portal; resolves at Settle, or when the request is dropped. */
  travel(req: PortalRequest, options?: TravelOptions): Promise<void>;
  /** Prepares the portal to `req` ahead of a click (pointer intent, keyboard focus, idle). */
  prepare(req: PortalRequest): void;
  /** Releases an unused preparation when its look or host leaves. Running travel is unaffected. */
  discardPrepared(): void;
  /** The destination signals "committed and laid out" (`usePortalArrival`). */
  arrive(arrivalKey: string): void;
  registerParticipant(participant: PortalParticipant): () => void;
  /** True from the moment a portal is past waiting for the switch until it settles. */
  blocksSwitch(): boolean;
  subscribeBlocking(listener: () => void): () => void;
}

interface Job {
  readonly req: PortalRequest;
  readonly options: TravelOptions;
  readonly arrivalKey: string;
  queued: boolean;
  arrived: boolean;
  /** The window was hidden: every wait ends at once. */
  hurried: boolean;
  /** Resolves when the job is hurried. */
  readonly hurriedSignal: Promise<void>;
  hurry(): void;
  readonly wakers: Set<() => void>;
  readonly resolve: () => void;
  readonly finished: Promise<void>;
  done: boolean;
}

/** One `director.prepare()` call: its own layer container and its result. */
interface Preparation {
  readonly container: HTMLElement;
  readonly result: Promise<{ director: PortalDirector; prepared: PreparedPortal }>;
}

interface PreparedEntry {
  arrivalKey: string;
  variant: PortalVariant;
  viewport: string;
  root: HTMLElement;
  chrome: HTMLElement;
  world: PortalContext["world"] | null;
  front: HTMLElement | null;
  back: HTMLElement | null;
  preparation: Preparation;
}

/** What a running portal holds; Settle releases all of it. */
interface Session {
  preparation: Preparation | null;
  portal: PreparedPortal | null;
  log: PortalLogHandle | null;
  release: (() => void) | null;
  committed: boolean;
  frozen: boolean;
}

const HURRIED: unique symbol = Symbol("hurried");
type Hurried = typeof HURRIED;

function ownsWorldSlots(experience: ExperienceId): boolean {
  return getThemePack(experience).ownsWorldSlots === true;
}

function viewportKey(ctx: PortalContext, experience: ExperienceId): string {
  return portalPreparationKey(ctx.viewport, ctx.look, ctx.regions, ownsWorldSlots(experience));
}

/** Every animation the portal may have created: layers, region parts and world slots. */
export function portalAnimations(ctx: PortalContext): Animation[] {
  const found = new Set<Animation>();
  const add = (list: Animation[]) => list.forEach((animation) => found.add(animation));
  add(ctx.root.getAnimations({ subtree: true }));
  for (const target of [ctx.regions.nav, ctx.regions.stage, ctx.regions.context]) {
    for (const part of target.parts) add(part.getAnimations());
  }
  add(ctx.regions.chrome.getAnimations());
  add(ctx.world.slotA().getAnimations({ subtree: true }));
  add(ctx.world.slotB().getAnimations({ subtree: true }));
  return [...found];
}

/**
 * The director's own animations: in the chosen preparation's container, on
 * a region part or on a world slot. Ambient loops (the world's drift) and
 * the destination's own animations are not among them.
 */
function directorAnimations(ctx: PortalContext, container: HTMLElement): Animation[] {
  const found = new Set<Animation>();
  const add = (list: Animation[]) => list.forEach((animation) => found.add(animation));
  add(container.getAnimations({ subtree: true }));
  for (const target of [ctx.regions.nav, ctx.regions.stage, ctx.regions.context]) {
    for (const part of target.parts) add(part.getAnimations());
  }
  add(ctx.world.slotA().getAnimations());
  add(ctx.world.slotB().getAnimations());
  return [...found];
}

function layersOf(container: HTMLElement): HTMLElement[] {
  return [...container.querySelectorAll<HTMLElement>(`[${PORTAL_LAYER_ATTRIBUTE}]`)];
}

function ignore(): undefined {
  return undefined;
}

export function createPortalEngine(host: PortalEngineHost): PortalEngine {
  let queue: PortalQueue<Job> = { running: null, pending: null };
  let prepared: PreparedEntry | null = null;
  let lastSettledAt: number | null = null;
  let pastSwitch = false;
  const participants = new Set<PortalParticipant>();
  const blockingListeners = new Set<() => void>();

  /** Runs one clean-up step; a throw is reported and never stops the next step. */
  const guard = (step: () => void) => {
    try {
      step();
    } catch (error) {
      host.report(error);
    }
  };

  const setBlocking = (value: boolean) => {
    if (pastSwitch === value) return;
    pastSwitch = value;
    for (const listener of blockingListeners) listener();
  };

  const eachParticipant = (hook: "freeze" | "settle" | "supersede") => {
    for (const participant of participants) guard(() => participant[hook]?.());
  };

  const waitForSwitch = (): Promise<void> =>
    new Promise((resolve) => {
      if (host.switchIdle()) {
        resolve();
        return;
      }
      const unsubscribe = host.onSwitchIdle(() => {
        if (!host.switchIdle()) return;
        unsubscribe();
        resolve();
      });
    });

  const variantFor = (job: Job, settings: PortalSettings): PortalVariant => {
    if (job.options.director !== undefined) return host.hidden() ? "instant" : "full";
    return choosePortalVariant({
      kind: job.req.kind,
      portals: settings.portals,
      reducedMotion: settings.reducedMotion,
      hidden: host.hidden(),
      sinceSettledMs: lastSettledAt === null ? null : host.now() - lastSettledAt,
      queued: job.queued,
    });
  };

  /** The crossfade of a request: a peer portal fades the stage only (design-system 5.3.7). */
  const crossfadeFor = (req: PortalRequest): PortalDirector =>
    createCrossfadeDirector(req.kind === "peer" ? { fadeMs: 160, stageOnly: true } : {});

  const directorFor = async (
    req: PortalRequest,
    variant: PortalVariant,
    settings: PortalSettings,
    options: TravelOptions,
  ): Promise<PortalDirector> => {
    if (options.director !== undefined) return options.director;
    if (variant === "instant" || (variant === "crossfade" &&
      !getThemePack(settings.experience).portalFallback)) return crossfadeFor(req);
    const kit = await host.kit(settings.experience);
    if (variant === "crossfade") return kit.fallbackPortal ?? crossfadeFor(req);
    if (req.kind === "peer") return kit.peerPortal ?? createPeerDirector(kit.peerAccent);
    const director =
      req.kind === "handoff" ? kit.handoff : variant === "quick" ? kit.quickPortal : kit.spacePortal;
    // The default kits have no layers: until a pack ships its portal, the crossfade plays.
    return director === INSTANT_DIRECTOR ? crossfadeFor(req) : director;
  };

  /** Starts one preparation in a container of its own, so only the chosen one is ever shown. */
  const startPreparation = (
    req: PortalRequest,
    director: PortalDirector | Promise<PortalDirector>,
    ctx: PortalContext,
  ): Preparation => {
    const container = host.container(ctx.root);
    const scoped: PortalContext = { ...ctx, root: container };
    const result = Promise.resolve(director).then(async (chosen) => ({
      director: chosen,
      prepared: await chosen.prepare(req, scoped),
    }));
    result.catch(ignore);
    return { container, result };
  };

  /** Drops a preparation: its layers leave at once, its director disposes when it lands. */
  const abandon = (preparation: Preparation) => {
    guard(() => preparation.container.remove());
    preparation.result.then(({ prepared: portal }) => guard(() => portal.dispose()), ignore);
  };
  const discardPrepared = () => {
    const entry = prepared;
    prepared = null;
    if (entry !== null) abandon(entry.preparation);
  };

  const takePrepared = (arrivalKey: string, variant: PortalVariant, ctx: PortalContext, experience: ExperienceId): Preparation | null => {
    const entry = prepared;
    prepared = null;
    if (entry === null) return null;
    if (entry.root === ctx.root && entry.chrome === ctx.regions.chrome &&
      entry.arrivalKey === arrivalKey && entry.variant === variant && entry.viewport === viewportKey(ctx, experience) &&
      (ownsWorldSlots(experience) ? (entry.world === ctx.world && entry.front === ctx.world.slotA() && entry.back === ctx.world.slotB()) : true)) {
      return entry.preparation;
    }
    abandon(entry.preparation);
    return null;
  };

  const within = async <T>(promise: Promise<T>, ms: number): Promise<T | "late"> =>
    Promise.race([promise, host.delay(Math.max(0, ms)).then(() => "late" as const)]);

  /**
   * Prepare within the 150 ms rule of design-system 5.3.2, counted once: the
   * variant's director, then the quick director with what is left of the
   * 150 ms (a quick director prepares without awaiting bakes, showing a dim
   * overlay for missing textures), then the crossfade, which is always ready.
   */
  const prepareInTime = async (
    job: Job,
    variant: PortalVariant,
    settings: PortalSettings,
    ctx: PortalContext,
  ): Promise<{ director: PortalDirector; prepared: PreparedPortal; variant: PortalVariant; preparation: Preparation }> => {
    const started = host.now();
    const first =
      takePrepared(job.arrivalKey, variant, ctx, settings.experience) ??
      startPreparation(job.req, directorFor(job.req, variant, settings, job.options), ctx);
    if (variant === "crossfade") return { ...(await first.result), variant, preparation: first };
    const hit = await within(first.result, PREPARE_WAIT_MS);
    if (hit !== "late") return { ...hit, variant, preparation: first };
    abandon(first);
    if (variant === "full" && job.options.director === undefined && job.req.kind !== "peer") {
      const quick = startPreparation(job.req, directorFor(job.req, "quick", settings, job.options), ctx);
      const second = await within(quick.result, PREPARE_WAIT_MS - (host.now() - started));
      if (second !== "late") return { ...second, variant: "quick", preparation: quick };
      abandon(quick);
    }
    const crossfade = startPreparation(job.req, crossfadeFor(job.req), ctx);
    return { ...(await crossfade.result), variant: "crossfade", preparation: crossfade };
  };

  /** Waits `ms`, or less once `until()` holds (checked on every arrival or hide). */
  const sleep = (job: Job, ms: number, until: () => boolean): Promise<void> =>
    new Promise((resolve) => {
      if (until()) {
        resolve();
        return;
      }
      let done = false;
      const finish = () => {
        done = true;
        job.wakers.delete(check);
        resolve();
      };
      const check = () => {
        if (!done && until()) finish();
      };
      job.wakers.add(check);
      void host.delay(Math.max(0, ms)).then(() => {
        if (!done) finish();
      });
    });

  const wake = (job: Job) => {
    for (const waker of [...job.wakers]) waker();
  };

  /** `promise`, or HURRIED as soon as the window hides. */
  const untilHurried = <T>(job: Job, promise: Promise<T>): Promise<T | Hurried> => {
    promise.catch(ignore);
    return Promise.race<T | Hurried>([promise, job.hurriedSignal.then((): Hurried => HURRIED)]);
  };

  /** A director phase, bounded: it ends early when hurried and throws when it overruns. */
  const phase = async (job: Job, promise: Promise<void>, nominalMs: number, name: string) => {
    const bound = host.delay(Math.max(0, nominalMs) + PHASE_OVERRUN_MS).then(() => "overrun" as const);
    const result = await Promise.race([untilHurried(job, promise), bound]);
    if (result === "overrun") throw new Error(`portal ${name} overran its ${nominalMs} ms`);
  };

  const finishNew = (ctx: PortalContext, existing: Set<Animation>) => {
    for (const animation of portalAnimations(ctx)) {
      if (existing.has(animation)) continue;
      try {
        animation.finish();
      } catch {
        // An infinite loop cannot finish; it keeps its pose.
      }
    }
  };

  const cancelNew = (ctx: PortalContext, existing: Set<Animation>) => {
    for (const animation of portalAnimations(ctx)) {
      if (!existing.has(animation)) animation.cancel();
    }
  };

  const showChrome = (visible: boolean) => {
    const chrome = host.chrome();
    if (chrome === null) return;
    const visibility = visible ? "visible" : "hidden";
    chrome.shield.style.visibility = visibility;
  };

  /**
   * Pauses the portal at `p` of its nominal timeline for review (development
   * only; never settles). Only the director's own animations are posed; the
   * ambient loops stay at their paused time.
   */
  const freezeAt = async (
    p: number,
    director: PortalDirector,
    portal: PreparedPortal,
    ctx: PortalContext,
    container: HTMLElement,
    job: Job,
    log: PortalLogHandle,
  ) => {
    const t = Math.max(0, Math.min(1, p)) * director.duration;
    const phaseA = directorAnimations(ctx, container);
    const pose = (animations: Animation[], time: number) => {
      for (const animation of animations) {
        animation.pause();
        animation.currentTime = time;
      }
    };
    pose(phaseA, t);
    if (t >= director.coverAt) host.startTransition(job.req.navigate);
    if (t >= director.revealAt) {
      // Phase B may also animate inside a world slot (its new world's overlays): what is
      // there before reveal() (an ambient loop) is left alone, what reveal() adds is posed.
      const slotAnimations = () => [
        ...ctx.world.slotA().getAnimations({ subtree: true }),
        ...ctx.world.slotB().getAnimations({ subtree: true }),
      ];
      const before = slotAnimations();
      void portal.reveal().catch(ignore);
      // A director may create phase B's animations over several frames (after
      // a decode or a worker message), and a choreography gives them their
      // start time at the next frame, which sets them running again. So every
      // phase-B animation is posed again on each frame, and the freeze
      // completes only once some exist and a few frames in a row added none,
      // so every run captures the same pose.
      const known = new Set([...phaseA, ...before]);
      const phaseB: Animation[] = [];
      let quiet = 0;
      const poseFresh = () => {
        const fresh = [...directorAnimations(ctx, container), ...slotAnimations()].filter(
          (animation) => !known.has(animation),
        );
        for (const animation of fresh) known.add(animation);
        phaseB.push(...fresh);
        pose(phaseB, t - director.revealAt);
        quiet = fresh.length === 0 ? quiet + 1 : 0;
      };
      poseFresh();
      quiet = 0;
      for (let frame = 0; frame < FREEZE_REVEAL_FRAMES; frame += 1) {
        if (phaseB.length > 0 && quiet >= FREEZE_QUIET_FRAMES) break;
        await host.frame();
        poseFresh();
      }
      pose(phaseA, t);
    }
    log.mark("frozen", p);
    log.end(host.now());
  };

  /**
   * The engine's own clean-up first, every step guarded, then the pack's
   * world swap and dispose, each guarded too.
   */
  const settle = (ctx: PortalContext, session: Session, existing: Set<Animation>, changesWorld: boolean) => {
    guard(() => cancelNew(ctx, existing));
    const { preparation } = session;
    if (preparation !== null) {
      guard(() => {
        for (const layer of layersOf(preparation.container)) {
          layer.style.willChange = "";
          layer.style.visibility = "hidden";
        }
      });
    }
    guard(() => showChrome(false));
    guard(() => session.release?.());
    guard(() => ctx.world.resume());
    if (session.committed) eachParticipant("settle");
    guard(() => session.log?.end(host.now()));
    const retired = changesWorld ? ctx.world.slotA() : ctx.world.slotB();
    if (changesWorld) guard(() => ctx.world.swap());
    guard(() => session.portal?.dispose());
    if (preparation !== null) guard(() => preparation.container.remove());
    guard(() => ctx.world.clearSpare?.(retired));
  };

  /**
   * After a director threw or overran: the regions fade in and, when the
   * place changes, the old world out and the new one in, holding until
   * Settle swaps the slots and cancels the fade in the same task.
   */
  const abortFade = async (ctx: PortalContext, changesWorld: boolean) => {
    const fade = (element: Element, from: number, to: number): LayerAnimation => ({
      element,
      keyframes: [{ opacity: from }, { opacity: to }],
      timing: { duration: ABORT_FADE_MS, easing: "ease-out" },
    });
    const layers = [...ctx.regions.nav.parts, ...ctx.regions.stage.parts, ...ctx.regions.context.parts].map(
      (part) => fade(part, 0, 1),
    );
    if (changesWorld) layers.push(fade(ctx.world.slotA(), 1, 0), fade(ctx.world.slotB(), 0, 1));
    const scene = choreograph(layers, { hold: true, startAtNextFrame: !host.hidden() });
    if (host.hidden()) scene.finish();
    await scene.finished.catch(ignore);
  };

  const run = async (job: Job) => {
    portalStore.setState({
      phase: "preparing",
      kind: job.req.kind,
      variant: null,
      arrivalKey: job.arrivalKey,
      queued: false,
    });
    await waitForSwitch();
    setBlocking(true);
    const settings = host.settings();
    let variant = variantFor(job, settings);
    const ctx = variant === "instant" ? null : host.context(settings);
    if (ctx === null) {
      host.startTransition(job.req.navigate);
      finishJob(job);
      return;
    }

    const existing = new Set(portalAnimations(ctx));
    const changesWorld = job.req.kind !== "peer" && !placesEqual(job.req.from.place, job.req.to.place);
    let navigated = false;
    const navigate = () => {
      if (navigated) return;
      navigated = true;
      host.startTransition(job.req.navigate);
    };
    const session: Session = {
      preparation: null,
      portal: null,
      log: null,
      release: null,
      committed: false,
      frozen: false,
    };
    const hurry = () => {
      finishNew(ctx, existing);
      job.hurry();
      wake(job);
    };
    let stopHidden: () => void = ignore;
    let stopViewport: () => void = ignore;
    try {
      try {
        stopHidden = host.onHidden(hurry);
        if (ownsWorldSlots(settings.experience)) stopViewport = host.onViewportChange?.(hurry) ?? ignore;
        if (host.hidden()) hurry();
        const ready = await prepareInTime(job, variant, settings, ctx);
        session.preparation = ready.preparation;
        session.portal = ready.prepared;
        void ready.prepared.cancelled?.then(hurry);
        variant = ready.variant;
        const { director, prepared: portal } = ready;

        // Commit.
        session.committed = true;
        eachParticipant("freeze");
        showChrome(true);
        session.release = holdAmbient();
        ctx.world.pause();
        for (const layer of layersOf(ready.preparation.container)) {
          layer.style.visibility = "visible";
          layer.style.willChange = "transform, opacity";
        }
        const log = beginPortalLog({ look: settings.look, kind: job.req.kind, variant }, host.now());
        session.log = log;
        portalStore.setState({ phase: "cover", variant });
        const freeze = import.meta.env.DEV ? takePortalFreeze(job.req.kind) : null;
        const covered = portal.cover();
        if (job.hurried) finishNew(ctx, existing);
        const first = await untilHurried(job, host.frame());
        const phaseAStart = first === HURRIED ? host.now() : first;
        log.mark("phaseAStart", phaseAStart);
        if (import.meta.env.DEV && freeze !== null && !job.hurried) {
          session.frozen = true;
          await freezeAt(freeze, director, portal, ctx, ready.preparation.container, job, log);
          return;
        }
        await phase(job, covered, director.coverAt, "cover");

        // Cover: the one sanctioned commit.
        navigate();
        log.mark("navigate", host.markTime());
        portalStore.setState({ phase: "hold" });

        // Reveal at max(revealAt, arrival), measured on phase A's clock.
        const nominal = phaseAStart + director.revealAt;
        await sleep(job, nominal - host.now(), () => job.hurried);
        await sleep(job, nominal + ARRIVAL_LIMIT_MS - host.now(), () => job.arrived || job.hurried);
        log.mark("arrived", job.arrived ? host.markTime() : null);
        portalStore.setState({ phase: "reveal" });
        const revealed = portal.reveal();
        if (job.hurried) {
          finishNew(ctx, existing);
          log.mark("phaseBStart", host.now());
        } else {
          const start = await untilHurried(job, host.frame());
          log.mark("phaseBStart", start === HURRIED ? host.now() : start);
        }
        log.mark("phaseBNominal", nominal);
        await phase(job, revealed, director.duration - director.revealAt, "reveal");
        log.mark("phaseBEnd", host.markTime());
      } catch (error) {
        host.report(error);
        guard(() => cancelNew(ctx, existing));
        navigate();
        const portal = session.portal;
        session.portal = null;
        guard(() => portal?.dispose());
        // Before Commit nothing was covered, so there is nothing to fade back in.
        if (session.committed) await abortFade(ctx, changesWorld);
      } finally {
        stopHidden();
        stopViewport();
      }
      if (!session.frozen) {
        portalStore.setState({ phase: "settle" });
        await host.idle();
      }
    } finally {
      if (!session.frozen) {
        settle(ctx, session, existing, changesWorld);
        lastSettledAt = host.now();
        finishJob(job);
      }
    }
  };

  const start = (job: Job) => {
    void run(job).catch((error: unknown) => {
      host.report(error);
      finishJob(job);
    });
  };

  function finishJob(job: Job) {
    if (job.done) return;
    job.done = true;
    job.resolve();
    setBlocking(false);
    const step = reducePortalQueue(queue, { type: "settled" });
    queue = step.queue;
    portalStore.setState({ ...IDLE_PORTAL_STATE });
    if (step.start !== null) start(step.start);
  }

  const createJob = (req: PortalRequest, options: TravelOptions): Job => {
    let resolve: () => void = ignore;
    const finished = new Promise<void>((done) => {
      resolve = done;
    });
    let signal: () => void = ignore;
    const hurriedSignal = new Promise<void>((done) => {
      signal = done;
    });
    const job: Job = {
      req: host.request(req),
      options,
      arrivalKey: req.arrivalKey,
      queued: false,
      arrived: false,
      hurried: false,
      hurriedSignal,
      hurry() {
        job.hurried = true;
        signal();
      },
      wakers: new Set(),
      resolve,
      finished,
      done: false,
    };
    return job;
  };

  return {
    travel(req, options = {}) {
      const job = createJob(req, options);
      const step = reducePortalQueue(queue, { type: "request", job });
      queue = step.queue;
      for (const dropped of step.dropped) dropped.resolve();
      if (step.start !== null) {
        start(step.start);
      } else if (queue.pending === job) {
        job.queued = true;
        portalStore.setState({ queued: true });
        eachParticipant("supersede");
      }
      return job.finished;
    },
    discardPrepared,
    prepare(original) {
      if (queue.running !== null || !host.switchIdle()) return;
      const req = host.request(original);
      const settings = host.settings();
      const variant = choosePortalVariant({
        kind: req.kind,
        portals: settings.portals,
        reducedMotion: settings.reducedMotion,
        hidden: host.hidden(),
        sinceSettledMs: lastSettledAt === null ? null : host.now() - lastSettledAt,
        queued: false,
      });
      if (variant === "crossfade" || variant === "instant") return;
      const same = prepared !== null && prepared.arrivalKey === req.arrivalKey && prepared.variant === variant;
      const ctx = host.context(settings);
      if (ctx === null) return;
      if (same && prepared !== null && prepared.root === ctx.root && prepared.chrome === ctx.regions.chrome &&
        prepared.viewport === viewportKey(ctx, settings.experience) &&
        (ownsWorldSlots(settings.experience) ? (prepared.world === ctx.world &&
          prepared.front === ctx.world.slotA() && prepared.back === ctx.world.slotB()) : true)) return;
      discardPrepared();
      const entry: PreparedEntry = {
        arrivalKey: req.arrivalKey,
        variant,
        viewport: viewportKey(ctx, settings.experience),
        root: ctx.root,
        chrome: ctx.regions.chrome,
        world: ownsWorldSlots(settings.experience) ? ctx.world : null,
        front: ownsWorldSlots(settings.experience) ? ctx.world.slotA() : null,
        back: ownsWorldSlots(settings.experience) ? ctx.world.slotB() : null,
        preparation: startPreparation(req, directorFor(req, variant, settings, {}), ctx),
      };
      entry.preparation.result.catch((error: unknown) => {
        host.report(error);
        if (prepared === entry) {
          prepared = null;
          abandon(entry.preparation);
        }
      });
      prepared = entry;
    },
    arrive(arrivalKey) {
      const job = queue.running;
      if (job === null || job.arrivalKey !== arrivalKey) return;
      job.arrived = true;
      wake(job);
    },
    registerParticipant(participant) {
      participants.add(participant);
      return () => participants.delete(participant);
    },
    blocksSwitch: () => pastSwitch,
    subscribeBlocking(listener) {
      blockingListeners.add(listener);
      return () => blockingListeners.delete(listener);
    },
  };
}

// ---------------------------------------------------------------------------
// The browser host and the app's one engine.

function rootZoom(): number {
  const zoom = Number.parseFloat(document.documentElement.style.zoom);
  return Number.isFinite(zoom) && zoom > 0 ? zoom : 1;
}

/** A rectangle in zoomed CSS px (design-system 8.8). */
function zoomed(rect: DOMRect, zoom: number): DOMRect {
  return new DOMRect(rect.x / zoom, rect.y / zoom, rect.width / zoom, rect.height / zoom);
}

function unionRect(parts: readonly HTMLElement[], zoom: number, fallback: DOMRect): DOMRect {
  if (parts.length === 0) return fallback;
  let left = Infinity;
  let top = Infinity;
  let right = -Infinity;
  let bottom = -Infinity;
  for (const part of parts) {
    const box = part.getBoundingClientRect();
    left = Math.min(left, box.left);
    top = Math.min(top, box.top);
    right = Math.max(right, box.right);
    bottom = Math.max(bottom, box.bottom);
  }
  return zoomed(new DOMRect(left, top, right - left, bottom - top), zoom);
}

function browserContext(settings: PortalSettings): PortalContext | null {
  const host = portalStore.getState().host;
  if (host === null) return null;
  const zoom = rootZoom();
  const viewport = { w: window.innerWidth / zoom, h: window.innerHeight / zoom, dpr: window.devicePixelRatio };
  const whole = new DOMRect(0, 0, viewport.w, viewport.h);
  const registered = getPortalRegions();
  const target = (parts: HTMLElement[]): RegionTarget => ({ parts, rect: unionRect(parts, zoom, whole) });
  const regions = {
    nav: target(registered?.nav ?? []),
    stage: target(registered === null ? [] : [registered.stage]),
    context: target(registered === null ? [] : [registered.context]),
    chrome: registered?.chrome ?? host.root,
  };
  return {
    root: host.root,
    world: getPortalWorld(),
    regions,
    worker: effects,
    textures,
    look: settings.look,
    reducedMotion: settings.reducedMotion,
    viewport,
  };
}

function timelineTime(): number {
  const current = document.timeline.currentTime;
  return typeof current === "number" ? current : performance.now();
}

const browserHost: PortalEngineHost = {
  now: () => performance.now(),
  markTime: timelineTime,
  frame: () =>
    new Promise((resolve) => {
      if (document.visibilityState === "hidden") {
        resolve(timelineTime());
        return;
      }
      let frame = 0;
      const done = () => {
        document.removeEventListener("visibilitychange", onHide);
        resolve(timelineTime());
      };
      const onHide = () => {
        if (document.visibilityState !== "hidden") return;
        cancelAnimationFrame(frame);
        done();
      };
      frame = requestAnimationFrame(done);
      document.addEventListener("visibilitychange", onHide);
    }),
  delay: (ms) => new Promise((resolve) => window.setTimeout(resolve, ms)),
  idle: () =>
    new Promise((resolve) => {
      if (typeof window.requestIdleCallback === "function") {
        window.requestIdleCallback(() => resolve(), { timeout: SETTLE_IDLE_TIMEOUT_MS });
      } else {
        window.setTimeout(resolve, 0);
      }
    }),
  hidden: () => document.visibilityState === "hidden",
  onHidden(listener) {
    const onChange = () => {
      if (document.visibilityState === "hidden") listener();
    };
    document.addEventListener("visibilitychange", onChange);
    return () => document.removeEventListener("visibilitychange", onChange);
  },
  onViewportChange(listener) {
    const key = () => `${window.innerWidth}x${window.innerHeight}@${window.devicePixelRatio}:${rootZoom()}`;
    let previous = key();
    const resized = () => { const next = key(); if (next !== previous) { previous = next; listener(); } };
    window.addEventListener("resize", resized);
    return () => window.removeEventListener("resize", resized);
  },
  startTransition,
  request(req) {
    const zoom = rootZoom();
    if (zoom === 1) return req;
    const convert = (rect: DOMRect | undefined) => (rect === undefined ? undefined : zoomed(rect, zoom));
    return {
      ...req,
      from: { ...req.from, origin: convert(req.from.origin) },
      to: { ...req.to, target: convert(req.to.target) },
    };
  },
  settings() {
    const effective = appliedAppearanceStore.getState().effective;
    return {
      look: effective.look,
      experience: effective.experience,
      portals: effective.portals,
      reducedMotion: effective.motion === "reduced",
    };
  },
  kit: (experience) => loadPackKits(experience).then((kits) => kits.portals),
  context: browserContext,
  container(root) {
    const container = root.ownerDocument.createElement("div");
    container.dataset.scope = "portal";
    container.dataset.part = "preparation";
    syncAnatomy(container);
    root.append(container);
    return container;
  },
  chrome() {
    const host = portalStore.getState().host;
    return host === null ? null : { shield: host.shield };
  },
  switchIdle: () => switchStatusStore.getState().phase === "idle",
  onSwitchIdle: (listener) => switchStatusStore.subscribe(listener),
  report(error) {
    if (import.meta.env.DEV) console.error("[hub] portal", error);
  },
};

/** The app's one portal engine. */
export const portalEngine: PortalEngine = createPortalEngine(browserHost);

let installed = false;

/**
 * Connects the engine to the experience switch once (`PortalHost` calls it
 * on mount): the switch waits for a running portal through a gate, and the
 * pack accents get the effects worker and the texture cache.
 */
export function installPortalRuntime(): void {
  if (installed) return;
  installed = true;
  registerSwitchGate({
    blocked: () => portalEngine.blocksSwitch(),
    subscribe: (listener) => portalEngine.subscribeBlocking(listener),
  });
  setSwitchAccentServices({ worker: effects, textures });
  let releaseAmbient: (() => void) | null = null;
  registerSwitchParticipant({
    freeze() {
      portalEngine.discardPrepared();
      releaseAmbient ??= holdAmbient();
    },
    settle() {
      releaseAmbient?.();
      releaseAmbient = null;
      textures.releaseExcept(appliedAppearanceStore.getState().effective.look);
    },
  });
}

export function registerPortalParticipant(participant: PortalParticipant): () => void {
  return portalEngine.registerParticipant(participant);
}
