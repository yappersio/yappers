// The relay jump (design-system 4.6 "Portal: Relay jump"; the mockup's
// `#portal` timeline, 1150 ms = depart 150 + relay 680 + arrive 320). Phase
// A (0 to 830, holding at `revealAt`): the place bursts out of its card and
// hard-cuts to its orange duotone with glitch slices; the hazard band sweeps
// right to left, pulling the sliding windows with it (departing place, the
// arriving place's lime duotone, then its full colour, which holds over the
// whole covered area); the HUD logs the jump, slashes streak past, blocks
// flicker. Phase B (830 to 1150): the HUD fades, the arriving place collapses
// into the new place card, the scrim lifts and the regions come in. Only
// transform and opacity animate; the door column and the title bar stay live.
// Raw durations and easings are allowed under `portal/**` (plan 6.6).
//
// The mockup's colour flicker of the departing place (`pt-src-col`, 7 % to
// 9.1 %) plays under the orange duotone, which is opaque from 6.1 %: it never
// shows, so the colour canvas does not animate. The grain holds still (it is
// baked into the scanline canvas; the mockup steps it, at 8 % opacity).

import type { PortalContext, PortalDirector, PortalRequest, PreparedPortal } from "../../../theme/themePack";
import { baseSpaceCode } from "../../../ui/art/spaceCode";
import { choreograph, type Choreography, type LayerAnimation } from "../../../ui/motion/choreograph";
import { bakeWorld, currentWorldTarget, worldKey } from "../../../ui/portal/worldBakeQueue";
import { doorIndexStore } from "../doorIndex";
import {
  BAND_KEYS,
  BAND_SKEW_DEG,
  BLOCKS,
  BLOCK_KEYS,
  DEPART_DRIFT,
  DESTINATION_SLICES,
  EASE,
  JUMP_COVER_AT,
  JUMP_MS,
  JUMP_REVEAL_AT,
  LOG_MS,
  LOG_STARTS,
  LOG_STEPS,
  SLASHES,
  SLASH_FROM,
  SLASH_MS,
  SLASH_TO,
  SLICE_KEYS,
  SOURCE_SLICES,
  ZOOM_KEYS,
} from "./curves";
import {
  SLICE_POSES,
  bandMeasures,
  buildJumpLayers,
  grainTile,
  jumpGeometry,
  pinTextures,
  readyWorld,
  zoomedRect,
  type JumpGeometry,
  type JumpLayers,
  type JumpText,
  type SlidingWindow,
} from "./layers";

/** Prepare waits this long for a missing world or the grain before it shows a stand-in (the engine waits 150 in all). */
const LATE_BAKE_WAIT_MS = 100;
/** A route label up to this long is its own code when leaving a route that is not a Space ("HOME"). */
const ROUTE_CODE_MAX = 4;

function wait(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/** A keyframe at `ms` on a phase of length `total`. */
type Key = { ms: number; easing?: string } & Record<string, string | number | undefined>;

export function keyframes(keys: readonly Key[], total: number): Keyframe[] {
  return keys.map(({ ms, easing, ...values }) => {
    const frame: Keyframe = { offset: Math.max(0, Math.min(1, ms / total)), ...values };
    if (easing !== undefined) frame.easing = easing;
    return frame;
  });
}

function animate(element: Element, keys: readonly Key[], total: number): LayerAnimation {
  return { element, keyframes: keyframes(keys, total), timing: { duration: total, easing: "linear" } };
}

/** The band position in area px at each of its keys (the mockup's `pt-bx`, scaled), plus `offset`. */
function bandKeys(geometry: JumpGeometry, offset: number, write: (e: number) => string): Key[] {
  const { slant } = bandMeasures(geometry);
  const first = BAND_KEYS[0];
  return [
    { ms: 0, transform: write(first.bx * geometry.area.w + slant / 2 + offset) },
    ...BAND_KEYS.map((key) => ({
      ms: key.at * JUMP_MS,
      easing: key.easing,
      transform: write(key.bx * geometry.area.w + slant / 2 + offset),
    })),
  ];
}

/** A sliding window and its content riding the band at `offset` px behind it. */
function slide(window: SlidingWindow, geometry: JumpGeometry, offset: number, total: number): LayerAnimation[] {
  return [
    animate(window.window, bandKeys(geometry, offset, window.outer), total),
    animate(window.content, bandKeys(geometry, offset, window.inner), total),
  ];
}

/** The place card's pose inside the area: translate to the card and scale to its width (origin 0 0). */
function cardPose(geometry: JumpGeometry): { transform: string; clip: number } {
  const scale = geometry.card.w / geometry.area.w;
  const visible = geometry.card.h / scale;
  return {
    transform: `translate(${geometry.card.x}px, ${geometry.card.y}px) scale(${scale})`,
    clip: Math.max(0, geometry.area.h - visible),
  };
}

function zoomKeys(geometry: JumpGeometry): Key[] {
  const pose = (key: (typeof ZOOM_KEYS)[number]) =>
    `translate(${key.x * geometry.kx}px, ${key.y * geometry.ky}px) scale(${key.scale})`;
  return [
    { ms: 0, transform: pose(ZOOM_KEYS[0]) },
    ...ZOOM_KEYS.map((key) => ({ ms: key.at * JUMP_MS, easing: key.easing, transform: pose(key) })),
  ];
}

/** The slices' poses (`pt-slice`, stepped): the sprite moves up one area height per pose. */
function spriteKeys(geometry: JumpGeometry): Key[] {
  return SLICE_KEYS.map((key) => ({
    ms: key.at * JUMP_MS,
    easing: "steps(1, end)",
    transform: `translateY(${-SLICE_POSES.indexOf(key.offset) * geometry.area.h}px)`,
  }));
}

/** The HUD's flicker in (the mockup's `pt-hud`), held at 1 through the hold. */
function hudIn(element: Element, total: number): LayerAnimation {
  return animate(
    element,
    [
      { ms: 0, opacity: 0 },
      { ms: 0.08 * JUMP_MS, opacity: 0 },
      { ms: 0.085 * JUMP_MS, opacity: 1 },
      { ms: 0.095 * JUMP_MS, opacity: 0.2 },
      { ms: 0.105 * JUMP_MS, opacity: 1 },
      { ms: total, opacity: 1 },
    ],
    total,
  );
}

/** Fades `element` out between `from` and `to`: 1 before, 0 after. */
function fadeOut(element: Element, from: number, to: number, total: number): LayerAnimation {
  return animate(
    element,
    [
      { ms: 0, opacity: 1 },
      { ms: from, opacity: 1 },
      { ms: to, opacity: 0 },
      { ms: total, opacity: 0 },
    ],
    total,
  );
}

/** The two halves of a moving bottom edge (`bottomClip`): `c` px of the content hidden. */
function clipTo(clip: { outer: Element; inner: Element }, from: number, to: number, easing: string, duration: number, until = duration): LayerAnimation[] {
  const keys = (sign: number): Key[] => [
    { ms: 0, easing, transform: `translateY(${sign * from}px)` },
    { ms: duration, transform: `translateY(${sign * to}px)` },
    { ms: until, transform: `translateY(${sign * to}px)` },
  ];
  return [animate(clip.outer, keys(-1), until), animate(clip.inner, keys(1), until)];
}

/** Phase A of the full jump: every layer starts at the shared clock and ends by `revealAt`. */
export function jumpPhaseA(layers: JumpLayers, geometry: JumpGeometry): LayerAnimation[] {
  const A = JUMP_REVEAL_AT;
  const { bw, lag } = bandMeasures(geometry);
  const card = cardPose(geometry);
  const departEnd = 0.13 * JUMP_MS;
  const steps = (element: Element, delay: number, from: string, to: string): LayerAnimation[] => [
    {
      element,
      keyframes: [{ transform: from }, { transform: to }],
      timing: { duration: LOG_MS, delay, easing: `steps(${LOG_STEPS}, end)`, fill: "backwards" },
    },
  ];
  return [
    // The scrim is the coverAt clock: it ends exactly at coverAt and holds.
    animate(
      layers.scrim,
      [
        { ms: 0, opacity: 0 },
        { ms: 0.03 * JUMP_MS, opacity: 1 },
        { ms: JUMP_COVER_AT, opacity: 1 },
      ],
      JUMP_COVER_AT,
    ),
    animate(
      layers.vignette,
      [
        { ms: 0, opacity: 0 },
        { ms: 0.03 * JUMP_MS, opacity: 1 },
        { ms: A, opacity: 1 },
      ],
      A,
    ),
    // Depart: out of the card, then drifting left as the band pushes it out.
    animate(
      layers.depart,
      [
        { ms: 0, easing: EASE.depart, transform: card.transform },
        { ms: departEnd, transform: "translate(0px, 0px) scale(1)" },
        { ms: A, transform: `translate(${DEPART_DRIFT * geometry.kx}px, 0px) scale(1)` },
      ],
      A,
    ),
    // The card's bottom edge (only when the card hides part of the place).
    ...(card.clip > 0.5 ? clipTo(layers.departClip, card.clip, 0, EASE.depart, departEnd, A) : []),
    // The orange duotone hard-cuts over the colour at 6.1 %, its slices stepping. The duotone is
    // opaque, so the colour under it goes in the same frame: nothing composites a hidden picture.
    animate(
      layers.srcDuo,
      [
        { ms: 0, opacity: 0 },
        { ms: 0.06 * JUMP_MS, opacity: 0, easing: "steps(1, end)" },
        { ms: 0.061 * JUMP_MS, opacity: 1 },
        { ms: A, opacity: 1 },
      ],
      A,
    ),
    animate(
      layers.srcColour,
      [
        { ms: 0, opacity: 1 },
        { ms: 0.06 * JUMP_MS, opacity: 1, easing: "steps(1, end)" },
        { ms: 0.061 * JUMP_MS, opacity: 0 },
        { ms: A, opacity: 0 },
      ],
      A,
    ),
    animate(layers.srcSprite, spriteKeys(geometry), A),
    animate(layers.dstSprite, spriteKeys(geometry), A),
    // The sliding windows on the band.
    ...slide(layers.src, geometry, 0, A),
    ...slide(layers.dduo, geometry, bw, A),
    ...slide(layers.dcol, geometry, bw + lag, A),
    ...slide(layers.scan, geometry, bw + lag, A),
    // The arriving place settles from the right while it zooms 1.08 to 1.
    animate(layers.dduoZoom, zoomKeys(geometry), A),
    animate(layers.dcolZoom, zoomKeys(geometry), A),
    // The band group: band, hairline, scan edge and tape.
    animate(layers.bandGroup, bandKeys(geometry, 0, (e) => `translateX(${e}px)`), A),
    // Scanlines and grain over the unresolved part.
    animate(
      layers.scan.content,
      [
        { ms: 0, opacity: 0 },
        { ms: 0.05 * JUMP_MS, opacity: 1 },
        { ms: A, opacity: 0.9 },
      ],
      A,
    ),
    // The HUD.
    ...[layers.hud, layers.prog, layers.fromHud, layers.toHud].map((element) => hudIn(element, A)),
    animate(
      layers.packet,
      [
        { ms: 0, transform: "translateX(0px)" },
        { ms: departEnd, easing: EASE.fill, transform: "translateX(0px)" },
        { ms: A, transform: "translateX(110px)" },
      ],
      A,
    ),
    animate(
      layers.fill.outer,
      [
        { ms: 0, transform: "translateX(-100%)" },
        { ms: departEnd, easing: EASE.fill, transform: "translateX(-100%)" },
        { ms: A, transform: "translateX(0%)" },
      ],
      A,
    ),
    animate(
      layers.fill.inner,
      [
        { ms: 0, transform: "translateX(100%)" },
        { ms: departEnd, easing: EASE.fill, transform: "translateX(100%)" },
        { ms: A, transform: "translateX(0%)" },
      ],
      A,
    ),
    ...layers.logLines.flatMap(({ outer, inner }, index) => [
      ...steps(outer, LOG_STARTS[index], "translateX(-100%)", "translateX(0%)"),
      ...steps(inner, LOG_STARTS[index], "translateX(100%)", "translateX(0%)"),
    ]),
    ...layers.blocks.map((block, index) =>
      animate(
        block,
        [...BLOCK_KEYS.map((key) => ({ ms: key.at * JUMP_MS + BLOCKS[index].delay, opacity: key.opacity })), { ms: A, opacity: 0 }],
        A,
      ),
    ),
    ...layers.slashes.map(
      (slash, index): LayerAnimation => ({
        element: slash,
        keyframes: [
          { transform: `translateX(${SLASH_FROM * geometry.kx}px) skewX(${BAND_SKEW_DEG}deg)` },
          { transform: `translateX(${SLASH_TO * geometry.kx}px) skewX(${BAND_SKEW_DEG}deg)` },
        ],
        timing: { duration: SLASH_MS, delay: SLASHES[index].delay, easing: EASE.slash, fill: "backwards" },
      }),
    ),
  ];
}

/** The new regions: visible from 850, sliding 14 px in; the parts share one set of keyframes (5.3.1). */
function regionsIn(regions: readonly Element[], delay: number): LayerAnimation[] {
  return regions.map((part) => ({
    element: part,
    keyframes: [
      { opacity: 0, transform: "translateX(-14px)" },
      { opacity: 1, transform: "none" },
    ],
    timing: { duration: 160, delay, easing: EASE.out, fill: "backwards" },
  }));
}

/**
 * Phase B of the full jump, in ms from its own start (nominally 830). At its
 * last frame every covering layer is transparent or outside the area.
 */
export function jumpPhaseB(layers: JumpLayers, geometry: JumpGeometry, regions: readonly Element[], collapse: boolean): LayerAnimation[] {
  const B = JUMP_MS - JUMP_REVEAL_AT;
  const at = (ms: number) => ms - JUMP_REVEAL_AT;
  const card = cardPose(geometry);
  const collapseEnd = at(0.94 * JUMP_MS);
  const scrimFrom = at(0.748 * JUMP_MS);
  const scrimTo = at(0.92 * JUMP_MS);
  return [
    ...[layers.hud, layers.prog, layers.fromHud, layers.toHud].map((element) => fadeOut(element, 0, at(899), B)),
    fadeOut(layers.scrim, scrimFrom, scrimTo, B),
    fadeOut(layers.vignette, scrimFrom, scrimTo, B),
    // The lime duotone steps out under the colour at 851 ms.
    animate(
      layers.dduo.window,
      [
        { ms: 0, opacity: 1, easing: "steps(1, end)" },
        { ms: at(0.741 * JUMP_MS), opacity: 0 },
        { ms: B, opacity: 0 },
      ],
      B,
    ),
    ...(collapse
      ? [
          animate(
            layers.dcolZoom,
            [
              { ms: 0, easing: EASE.collapse, transform: "translate(0px, 0px) scale(1)" },
              { ms: collapseEnd, transform: card.transform },
              { ms: B, transform: card.transform },
            ],
            B,
          ),
          ...(card.clip > 0.5 ? clipTo(layers.dcolClip, 0, card.clip, EASE.collapse, collapseEnd, B) : []),
          // Collapsed into the card, the colour gives way to the card itself.
          fadeOut(layers.dcol.window, collapseEnd, B, B),
        ]
      : // Without a card to collapse into (the handoff) the colour lifts with the scrim.
        [fadeOut(layers.dcol.window, scrimFrom, scrimTo, B)]),
    ...regionsIn(regions, at(850)),
  ];
}

export interface JumpOptions {
  /** Where the departing place bursts from when no place card is on screen (the onboarding poster). */
  origin?: (ctx: PortalContext) => DOMRect | null;
  /** The arriving place collapses into a place card (Space travel); the handoff has none. */
  collapse: boolean;
}

/** The place card on screen, if any (the nav column's `SpaceHeader` card), in zoomed CSS px. */
export function placeCard(ctx: PortalContext): DOMRect | null {
  for (const part of ctx.regions.nav.parts) {
    const card = part.querySelector<HTMLElement>('[data-scope="space-header"][data-part="root"]');
    if (card !== null) return zoomedRect(card);
  }
  return null;
}

/** The code of a route that is not a Space (Home, Messages): a short label as it is, else its 11.3 code. */
function routeCode(label: string): string {
  return [...label].length <= ROUTE_CODE_MAX ? label : baseSpaceCode(label) || label;
}

/** The HUD's words: codes, names, the doors' indices ("NODE 01", by Space id) and the facts the backend reported. */
export function jumpText(req: PortalRequest): JumpText {
  const { indices, current } = doorIndexStore.getState();
  const leavingSpace = req.from.code !== undefined;
  const toSpace = req.arrivalKey.startsWith("space:") ? req.arrivalKey.slice("space:".length) : null;
  return {
    fromCode: req.from.code ?? routeCode(req.from.label),
    toCode: req.to.code ?? routeCode(req.to.label),
    fromLabel: req.from.label,
    toLabel: req.to.label,
    fromIndex: leavingSpace && current !== null ? (indices.get(current) ?? null) : null,
    toIndex: toSpace === null ? null : (indices.get(toSpace) ?? null),
    fromMembers: req.from.facts?.members ?? null,
    toMembers: req.to.facts?.members ?? null,
  };
}

/** Repaints the departing and arriving pictures when their late bakes land, until disposed. */
export function paintLateBakes(layers: JumpLayers, bakes: ReadonlyArray<Promise<string | null> | null>, ready: ReadonlyArray<string | null>): () => void {
  let disposed = false;
  (["source", "destination"] as const).forEach((side, index) => {
    const bake = bakes[index];
    if (bake === null || ready[index] !== null) return;
    void bake.then((key) => {
      if (!disposed && key !== null) layers.paintLate(side, key);
    });
  });
  return () => {
    disposed = true;
  };
}

export function createJumpDirector(options: JumpOptions): PortalDirector {
  return {
    duration: JUMP_MS,
    coverAt: JUMP_COVER_AT,
    revealAt: JUMP_REVEAL_AT,
    async prepare(req, ctx): Promise<PreparedPortal> {
      // A resident world is drawn as it is. A missing one is baked, and
      // Prepare waits for it only briefly: the layers show a dim stand-in and
      // repaint when the bake lands (a jump never waits long for a picture).
      const target = currentWorldTarget();
      const keys = [worldKey(req.from.place, target), worldKey(req.to.place, target)];
      const places = [req.from.place, req.to.place];
      const bakes = keys.map((key, index) =>
        readyWorld(key) === null ? bakeWorld(places[index], target).catch(() => null) : null,
      );
      let grain: ImageBitmap | null = null;
      const pending: Array<Promise<unknown>> = [
        ...bakes.filter((bake): bake is Promise<string | null> => bake !== null),
        grainTile().then((tile) => {
          grain = tile;
        }),
      ];
      await Promise.race([Promise.all(pending), wait(LATE_BAKE_WAIT_MS)]);
      const ready = keys.map(readyWorld);
      const unpin = pinTextures(ready);
      const origin = options.origin?.(ctx) ?? placeCard(ctx);
      const geometry = jumpGeometry(ctx, origin);
      const layers = buildJumpLayers(ctx.root, geometry, ready[0], ready[1], jumpText(req), {
        quick: false,
        srcSlices: SOURCE_SLICES,
        dstSlices: DESTINATION_SLICES,
        blocks: BLOCKS,
        slashes: SLASHES,
        grain,
      });
      const stopLate = paintLateBakes(layers, bakes, ready);
      const regions = [...ctx.regions.nav.parts, ...ctx.regions.stage.parts, ...ctx.regions.context.parts];
      const phases: Choreography[] = [];
      return {
        async cover() {
          const phase = choreograph(jumpPhaseA(layers, geometry), { hold: true });
          phases.push(phase);
          // The first layer is the scrim, whose animation ends at coverAt.
          await phase.animations[0].finished;
        },
        async reveal() {
          const phase = choreograph(jumpPhaseB(layers, geometry, regions, options.collapse), { hold: true });
          phases.push(phase);
          await phase.finished;
        },
        dispose() {
          stopLate();
          for (const phase of phases) phase.cancel();
          layers.stage.remove();
          unpin();
        },
      };
    },
  };
}

export const spacePortal: PortalDirector = createJumpDirector({ collapse: true });
