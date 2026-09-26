// The block rebuild (design-system 4.5 "Portal: Block rebuild"; the
// mockup's `#portal`, 1100 ms clock, the last block gone by 1100). The
// worker draws every block on one canvas over the area under the skyline
// bar (`workerDraw.ts`); this director prepares its pictures, attaches the
// canvas and plays the DOM around it. Phase A (0 to 693, holding): the
// canvas's own clock, the travel card stepping in through its dither copies
// at 330 and its meter filling segment by segment (11 of 16 by 693). Phase
// B (from the reveal): the worker's dither-out from each block's `d0`,
// re-based on the reveal's start, the meter's last 5 segments by 862 and
// the card stepping out at 891 to 990. `coverAt` 260: the dither-in is
// complete everywhere. The skyline's beacon sinks and rises with the
// switcher (live). Only the canvas, the card and its copies are layers.
//
// A worker canvas has no seek, so a review freeze (development only) is
// taken from the phase clocks: when the engine poses them, the director
// draws that frame with the same program on a 2D canvas and shows it
// instead of the running one.

import type { PortalContext, PortalDirector, PortalRequest, PreparedPortal } from "../../../theme/themePack";
import { choreograph, type Choreography, type LayerAnimation } from "../../../ui/motion/choreograph";
import type { WorkerCanvas, WorkerProgramRef } from "../../../ui/portal/effectsClient";
import { textures } from "../../../ui/portal/textureCache";
import { workerProgram } from "../../../ui/portal/workerDrawRegistry";
import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { ARTWORK_MOSAIC, MOSAIC_ALPHABET, MOSAIC_COARSE, MOSAIC_FINE } from "./artworkMosaic";
import { experiencePixelMessages as enPixel } from "../../../../i18n/catalogs/en/experiencePixel";
import { experiencePixelMessages as trPixel } from "../../../../i18n/catalogs/tr/experiencePixel";
import { CARD_FULL, CARD_IN, CARD_OUT, MOSAIC_PX, PORTAL_COVER_AT_MS, PORTAL_DURATION_MS, PORTAL_MS, PORTAL_REVEAL_AT_MS, heldKeys } from "./curves";
import {
  bakePicture,
  canvasLayer,
  cardLayers,
  coveredArea,
  meterFill,
  readyPicture,
  type Area,
  type CardLayers,
  type PortalPicture,
} from "./layers";
// The worker's programs, registered here too: a review freeze draws its still frame with them.
import "./workerDraw";

/** The meter's first step: segment k fills at `.3 + (k + .5) / 32`, i.e. `METER_T0 + (k + 1) / 32`. */
const METER_T0 = 0.3 - 0.5 / 32;
/** Segments filled by the end of phase A. */
const METER_A = 11;

/** Held opacity keys over `total` ms from `[from, to)` windows in fractions of the 1100 ms clock (`base` ms subtracted). */
function windows(spans: ReadonlyArray<readonly [number, number]>, total: number, base: number): Keyframe[] {
  const keys: Array<readonly [number, { opacity: number }]> = [[0, { opacity: 0 }]];
  for (const [from, to] of spans) {
    const a = (from * PORTAL_MS - base) / total;
    const b = (to * PORTAL_MS - base) / total;
    if (b <= 0 || a >= 1) continue;
    if (a <= 0) keys[0] = [0, { opacity: 1 }];
    else keys.push([a, { opacity: 1 }]);
    if (b < 1) keys.push([b, { opacity: 0 }]);
  }
  keys.push([1, keys[keys.length - 1][1]]);
  return heldKeys(keys);
}

function hold(element: Element, keyframes: Keyframe[], duration: number): LayerAnimation {
  return { element, keyframes, timing: { duration, easing: "linear" } };
}

/** The meter fill's held steps for segments `first` to `last`, over a phase of `total` ms starting at `base` ms. */
function meterSteps(card: CardLayers, first: number, last: number, total: number, base: number): Keyframe[] {
  const at = meterFill;
  const keys: Array<readonly [number, { transform: string }]> = [[0, { transform: at(first - 1) }]];
  for (let segments = first; segments <= last; segments += 1) {
    keys.push([((METER_T0 + segments / 32) * PORTAL_MS - base) / total, { transform: at(segments) }]);
  }
  keys.push([1, { transform: at(last) }]);
  return heldKeys(keys);
}

function phaseA(card: CardLayers | null): LayerAnimation[] {
  if (card === null) return [];
  const A = PORTAL_REVEAL_AT_MS;
  const [in25, in50, in75] = CARD_IN;
  return [
    hold(card.card, windows([[CARD_FULL[0], CARD_FULL[1]]], A, 0), A),
    hold(card.copies[25], windows([[in25[0], in25[1]]], A, 0), A),
    hold(card.copies[50], windows([[in50[0], in50[1]]], A, 0), A),
    hold(card.copies[75], windows([[in75[0], in75[1]]], A, 0), A),
    hold(card.fill, meterSteps(card, 1, METER_A, A, 0), A),
  ];
}

function phaseB(card: CardLayers | null): LayerAnimation[] {
  if (card === null) return [];
  const B = PORTAL_DURATION_MS - PORTAL_REVEAL_AT_MS;
  const base = PORTAL_REVEAL_AT_MS;
  const [out75, out50, out25] = CARD_OUT;
  return [
    hold(card.card, windows([[CARD_FULL[0], CARD_FULL[1]]], B, base), B),
    hold(card.copies[75], windows([[out75[0], out75[1]]], B, base), B),
    hold(card.copies[50], windows([[out50[0], out50[1]]], B, base), B),
    hold(card.copies[25], windows([[out25[0], out25[1]]], B, base), B),
    hold(card.fill, meterSteps(card, METER_A + 1, 16, B, base), B),
    // Each copy's meter is full from the moment the last segment fills (0.784).
    ...card.fullFills.map((fill) => hold(fill, windows([[0.784, 2]], B, base), B)),
  ];
}

/**
 * Calls `onSeek` with the pose the engine gives a paused clock (a review
 * freeze sets `currentTime` on every portal animation). Development only.
 */
function watchSeek(clock: Animation, offset: number, onSeek: (ms: number) => void): void {
  if (!import.meta.env.DEV) return;
  const descriptor = Object.getOwnPropertyDescriptor(Animation.prototype, "currentTime");
  const { get, set } = descriptor ?? {};
  if (get === undefined || set === undefined) return;
  Object.defineProperty(clock, "currentTime", {
    configurable: true,
    get: () => get.call(clock) as CSSNumberish | null,
    set: (value: CSSNumberish | null) => {
      set.call(clock, value);
      if (clock.playState === "paused" && typeof value === "number") onSeek(offset + value);
    },
  });
}

/** A clock that finishes at `duration` (the canvas's own, invisible: it holds its opacity). */
function clockOf(canvas: HTMLCanvasElement, duration: number): LayerAnimation {
  return { element: canvas, keyframes: [{ opacity: 1 }, { opacity: 1 }], timing: { duration } };
}

export interface RebuildOptions {
  program: "space" | "quick";
  coverAt: number;
  revealAt: number;
  duration: number;
  /** The travel card (the full rebuild and the handoff). */
  card: boolean;
  /** Prepare waits for a picture it has to make (never the quick director). */
  waitForPictures: boolean;
  /** The words of the card, from the request. */
  cardText?(req: PortalRequest): { entering: string; facts: string[] };
}

/**
 * The pictures of both places: from the cache, or made now (the full
 * director waits for them: when that runs past the engine's 150 ms, the
 * engine plays the quick director), or missing where the quick director
 * does not wait (the worker then draws the void).
 */
async function pictures(req: PortalRequest, area: Area, ctx: PortalContext, waitFor: boolean) {
  const { look, viewport } = ctx;
  const places = [req.from.place, req.to.place];
  const ready = places.map((place) => readyPicture(place, area, look, viewport.dpr));
  const bakes = places.map((place, index) => (ready[index] === null ? bakePicture(place, area, look, viewport.dpr) : null));
  if (waitFor) await Promise.all(bakes);
  return places.map((place, index) => ready[index] ?? readyPicture(place, area, look, viewport.dpr));
}

function refOf(
  program: RebuildOptions["program"],
  area: Area,
  places: readonly PlaceRef[],
  found: ReadonlyArray<PortalPicture | null>,
): WorkerProgramRef {
  const params: Record<string, number | string | boolean> = {
    areaW: area.w,
    areaH: area.h,
    originX: MOSAIC_PX,
    originY: area.h - MOSAIC_PX,
  };
  (["a", "b"] as const).forEach((side, index) => {
    const picture = found[index];
    params[`${side}Mode`] = picture === null ? "flat" : picture.mode;
    if (picture !== null) {
      params[`${side}SpanW`] = picture.spanW;
      params[`${side}SpanH`] = picture.spanH;
    }
    const artwork = places[index].kind === "artwork" ? ARTWORK_MOSAIC[places[index].id] : null;
    if (artwork !== null) {
      params[`${side}Palette`] = artwork.palette.join(",");
      params[`${side}Fine`] = artwork.fine;
      params[`${side}Coarse`] = artwork.coarse;
    }
  });
  params.alphabet = MOSAIC_ALPHABET;
  params.fineCols = MOSAIC_FINE.cols;
  params.fineRows = MOSAIC_FINE.rows;
  params.coarseCols = MOSAIC_COARSE.cols;
  params.coarseRows = MOSAIC_COARSE.rows;
  return { experience: "pixel", program, params };
}

async function clones(found: ReadonlyArray<PortalPicture | null>): Promise<ImageBitmap[]> {
  const bitmaps = await Promise.all(found.map((picture) => (picture === null ? null : textures.cloneForRenderer(picture.key))));
  return bitmaps.filter((bitmap): bitmap is ImageBitmap => bitmap !== null);
}

export function createRebuildDirector(options: RebuildOptions): PortalDirector {
  return {
    duration: options.duration,
    coverAt: options.coverAt,
    revealAt: options.revealAt,
    async prepare(req, ctx): Promise<PreparedPortal> {
      const area = coveredArea(ctx);
      const found = await pictures(req, area, ctx, options.waitForPictures);
      const unpin = found.map((picture) => (picture === null ? () => undefined : textures.pin(picture.key)));
      const canvas = canvasLayer(ctx, area);
      const input = () => ({ width: canvas.width, height: canvas.height, dpr: ctx.viewport.dpr });
      let worker: WorkerCanvas;
      try {
        worker = await ctx.worker.attach(canvas, refOf(options.program, area, [req.from.place, req.to.place], found), { ...input(), bitmaps: await clones(found) });
      } catch (error) {
        canvas.remove();
        unpin.forEach((release) => release());
        throw error;
      }
      const words = options.cardText?.(req);
      const card =
        options.card && words !== undefined
          ? cardLayers(ctx, area, { from: req.from.label, to: req.to.label, entering: words.entering, facts: words.facts }, req.to.place)
          : null;
      const phases: Choreography[] = [];
      let still: HTMLCanvasElement | null = null;
      // A review freeze: the same program draws the posed frame at once on a 2D canvas over the
      // running one, from the texture cache's own pictures (development only; no worker round trip).
      const seek = (ms: number) => {
        const program = workerProgram("pixel", options.program);
        const next = canvasLayer(ctx, area);
        const context = next.getContext("2d");
        if (program === null || context === null) {
          next.remove();
          return;
        }
        const bitmaps = found.flatMap((picture) => {
          const bitmap = picture === null ? null : textures.get(picture.key);
          return bitmap === null ? [] : [bitmap];
        });
        const params = refOf(options.program, area, [req.from.place, req.to.place], found).params ?? {};
        const frame = program.create({ width: next.width, height: next.height, dpr: ctx.viewport.dpr, params, bitmaps });
        frame(context as unknown as OffscreenCanvasRenderingContext2D, ms);
        next.style.visibility = "visible";
        canvas.style.visibility = "hidden";
        still?.remove();
        still = next;
      };
      return {
        async cover() {
          const clock = clockOf(canvas, options.coverAt);
          const phase = choreograph([clock, ...phaseA(card)], { hold: true });
          phases.push(phase);
          watchSeek(phase.animations[0], 0, seek);
          void phase.ready.then((start) => worker.start(start));
          await phase.animations[0].finished;
        },
        async reveal() {
          const clock = clockOf(canvas, options.duration - options.revealAt);
          const phase = choreograph([clock, ...phaseB(card)], { hold: true });
          phases.push(phase);
          watchSeek(phase.animations[0], options.revealAt, seek);
          void phase.ready.then((start) => worker.reveal(start));
          // A hurried portal finishes the clock: the canvas jumps to its last frame too.
          void phase.animations[0].finished.then(
            () => worker.finish(),
            () => undefined,
          );
          await Promise.all([phase.finished, worker.done]);
        },
        dispose() {
          for (const phase of phases) phase.cancel();
          worker.dispose();
          canvas.remove();
          still?.remove();
          card?.remove();
          unpin.forEach((release) => release());
        },
      };
    },
  };
}

/** The card's words in the document's language: "Entering", then the destination's facts the backend reported. */
export function cardWords(req: PortalRequest): { entering: string; facts: string[] } {
  const text = document.documentElement.lang.toLowerCase().startsWith("tr") ? trPixel.portal : enPixel.portal;
  const facts: string[] = [];
  if (req.to.facts?.channels !== undefined) facts.push(text.channels(req.to.facts.channels));
  if (req.to.facts?.members !== undefined) facts.push(text.members(req.to.facts.members));
  return { entering: text.entering, facts };
}

export const spacePortal: PortalDirector = createRebuildDirector({
  program: "space",
  coverAt: PORTAL_COVER_AT_MS,
  revealAt: PORTAL_REVEAL_AT_MS,
  duration: PORTAL_DURATION_MS,
  card: true,
  waitForPictures: true,
  cardText: cardWords,
});
