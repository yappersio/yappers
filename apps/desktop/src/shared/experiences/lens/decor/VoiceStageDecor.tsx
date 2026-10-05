// Aperture's depth-of-field voice stage (design-system 4.3; the mockup's
// `.stage`, `.stage__place`, `.stage__veil`, `.bokeh` and `.stage__frame`):
// the Space's place far out of focus behind a white veil, with soft bokeh
// discs, under the voice lenses. All of it is one bitmap, painted once per
// stage size at half resolution (it is blurred by 30 px anyway): the place
// framed as the mockup frames it (150 % of the stage's bleed box, at 64 %
// 16 %), blurred and brightened, the veil's two gradients, the discs in
// `screen`. A new size is painted once the stage stops resizing (150 ms),
// at idle; the old picture stays meanwhile. The frame's inner rim is the
// skin's. Graphite paints the same stage at dusk (a dark base and veil).
// Raw colours are allowed in this module (plan 6.6): it paints a canvas.

import { useEffect, useRef } from "react";
import { useStore } from "zustand";

import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { DecorSlotProps } from "../../../theme/decorSlots";
import { CATALOG_SIZE } from "../../../ui/art/catalogModel";
import { STAGE_BOKEH, drawBokeh } from "../art/bokeh";
import { SCENE_H, SCENE_W } from "../art/scenes";
import { acquireApertureBitmap } from "./aperture";

/** `.stage__place`: `inset: -90px`, `background-size: 150% auto`, at 64 % 16 %, `blur(30px) saturate(1.3) brightness(1.08)`. */
const BLEED = 90;
const PLACE_SCALE = 1.5;
const PLACE_POSITION = [0.64, 0.16] as const;
const PLACE_FILTER = { blur: 30, saturate: 1.3, brightness: 1.08 } as const;
/** The bitmap's resolution against the stage's device pixels. */
const RESOLUTION = 0.5;
const SETTLE_MS = 150;
/** The stage's own colour under the place (`.stage` background) and the veil's white; Graphite's dusk twins. */
const STAGE_TONES = {
  "lens-light": { base: "#D9E3F1", veil: "255,255,255" },
  "lens-dark": { base: "#1B2130", veil: "18,19,21" },
} as const;
/** `.bokeh`: `filter: blur(1.5px)`. */
const BOKEH_BLUR = 1.5;

type Size = { w: number; h: number };

/** Paints the stage backdrop for a `size` CSS px stage into `canvas`. */
export async function paintStage(
  canvas: HTMLCanvasElement,
  place: PlaceRef,
  size: Size,
  dpr: number,
  tones: (typeof STAGE_TONES)[keyof typeof STAGE_TONES],
  isCurrent: () => boolean,
  signal?: AbortSignal,
): Promise<void> {
  const bw = size.w + 2 * BLEED;
  const bh = size.h + 2 * BLEED;
  const aspect = place.kind === "catalog" ? CATALOG_SIZE.w / CATALOG_SIZE.h : SCENE_W / SCENE_H;
  const W = PLACE_SCALE * bw;
  const H = W / aspect;
  // `background-position: 64% 16%` as the focal point the aperture framing takes.
  const f: [number, number] = [(bw / 2 - (bw - W) * PLACE_POSITION[0]) / W, (bh / 2 - (bh - H) * PLACE_POSITION[1]) / H];
  const scale = dpr * RESOLUTION;
  const lease = acquireApertureBitmap(place, Math.round(bw * RESOLUTION), Math.round(bh * RESOLUTION), W * RESOLUTION, f, dpr);
  const release = () => lease.release();
  if (signal?.aborted) release();
  signal?.addEventListener("abort", release, { once: true });
  try {
    await lease.borrow(async (picture) => {
      if (!isCurrent() || signal?.aborted) return;
      await new Promise<void>((resolve) => window.requestIdleCallback(() => resolve(), { timeout: 500 }));
      if (!isCurrent() || signal?.aborted) return;
      const width = Math.max(1, Math.round(size.w * scale));
      const height = Math.max(1, Math.round(size.h * scale));
      canvas.width = width;
      canvas.height = height;
      const ctx = canvas.getContext("2d");
      if (ctx === null) return;
      ctx.fillStyle = tones.base;
      ctx.fillRect(0, 0, width, height);
      ctx.filter = `blur(${(PLACE_FILTER.blur * scale).toFixed(1)}px) saturate(${PLACE_FILTER.saturate}) brightness(${PLACE_FILTER.brightness})`;
      ctx.drawImage(picture, -BLEED * scale, -BLEED * scale, bw * scale, bh * scale);
      ctx.filter = "none";
      // `.stage__veil`.
      const radial = ctx.createRadialGradient(width / 2, height * 0.46, 0, width / 2, height * 0.46, 1);
      radial.addColorStop(0, `rgba(${tones.veil},0.30)`);
      radial.addColorStop(1, `rgba(${tones.veil},0.06)`);
      ctx.save();
      ctx.translate(width / 2, height * 0.46);
      ctx.scale(width * 0.64, height * 0.58);
      ctx.translate(-width / 2, -height * 0.46);
      ctx.fillStyle = radial;
      ctx.fillRect(0, 0, width, height);
      ctx.restore();
      // Outside the 64 % x 58 % ellipse the veil holds its last stop.
      const linear = ctx.createLinearGradient(0, 0, 0, height);
      linear.addColorStop(0, `rgba(${tones.veil},0.16)`);
      linear.addColorStop(0.4, `rgba(${tones.veil},0)`);
      linear.addColorStop(1, `rgba(${tones.veil},0.34)`);
      ctx.fillStyle = linear;
      ctx.fillRect(0, 0, width, height);
      drawBokeh(ctx, STAGE_BOKEH, { x: scale, y: scale }, BOKEH_BLUR, "screen");
    });
  } finally {
    signal?.removeEventListener("abort", release);
    lease.release();
  }
}

export function VoiceStageDecor({ place }: DecorSlotProps["VoiceStageDecor"]) {
  const root = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const tones = look === "lens-dark" ? STAGE_TONES["lens-dark"] : STAGE_TONES["lens-light"];
  const placeId = place.kind === "catalog" ? `catalog:${place.id}` : `gen:${place.seed}:${place.variant}`;
  useEffect(() => {
    const element = root.current;
    const target = canvas.current;
    if (element === null || target === null) return undefined;
    let generation = 0;
    let timer = 0;
    let painted: Size | null = null;
    let pending: AbortController | null = null;
    const schedule = (size: Size) => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        if (painted !== null && painted.w === size.w && painted.h === size.h) return;
        const mine = (generation += 1);
        pending?.abort();
        const controller = new AbortController();
        pending = controller;
        void paintStage(target, place, size, dpr, tones, () => mine === generation, controller.signal).then(
          () => {
            if (mine === generation) painted = size;
          },
          () => undefined,
        );
      }, painted === null ? 0 : SETTLE_MS);
    };
    const observer = new ResizeObserver(([entry]) => {
      const box = entry?.contentRect;
      if (box !== undefined && box.width > 0 && box.height > 0) schedule({ w: Math.round(box.width), h: Math.round(box.height) });
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
      window.clearTimeout(timer);
      generation += 1;
      pending?.abort();
    };
    // `placeId` names the place (the ref object is new on every render).
  }, [placeId, dpr, tones]);
  return (
    <div ref={root} data-scope="voice-stage-decor" data-part="root" data-decor="" aria-hidden="true"
      className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-root"
    >
      <canvas ref={canvas} data-scope="voice-stage-decor" data-part="place"
        className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-place"
      />
      <div data-scope="voice-stage-decor" data-part="frame"
        className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-frame"
      />
    </div>
  );
}
