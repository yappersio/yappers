import { anatomyProps } from "../../../ui/anatomy";
// A place seen through an aperture (design-system 4.3; the mockup's
// `frame()` and `.lens__img`): the picture a lens, the channel start or a
// peek shows is cut from the place at the mockup's framing -- the image
// `W` CSS px wide with the normalised point `f` at the box's centre,
// clamped so the box stays covered -- as a bitmap at the box's device size:
// an artwork's crop straight from the decoded artwork, a generated place's
// scene region rasterised. Nothing large is ever painted into a small box.
// The bitmaps are shared by every aperture of the same place, box and
// framing (a bounded cache); each aperture draws its copy once, into its own
// canvas, and optionally a softened copy (the mockup's inactive lens,
// `blur(.7px) saturate(.72) brightness(1.02)`) baked with it, so a lens
// changes focus by opacity alone.

import { useEffect, useRef, useState } from "react";
import { useStore } from "zustand";

import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { decodeImage, rasterizeSvg } from "../../../ui/art/artRaster";
import { ARTWORK_SIZE, ARTWORK_SOURCE, type ArtworkId } from "../../../ui/art/artworks";
import { placeKey } from "../../../ui/art/placeModel";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { sceneSvg } from "../art/renderPlace";
import { SCENE_H, SCENE_W, frameBox } from "../art/scenes";
import { DRIFT_MS } from "../portal/curves";

const ARTWORK_ASPECT = ARTWORK_SIZE.w / ARTWORK_SIZE.h;
const SCENE_ASPECT = SCENE_W / SCENE_H;
/** The most aperture bitmaps kept at once (a lens row, peeks, starts, the stage). */
const CACHE_LIMIT = 48;
/** The inactive lens's softening (`.lens__img` filter), per CSS px of blur. */
export const SOFT_FILTER = { blur: 0.7, saturate: 0.72, brightness: 1.02 } as const;

const decodedArtworks = new Map<ArtworkId, Promise<HTMLImageElement>>();
const bitmaps = new Map<string, Promise<ImageBitmap>>();

function decodedArtwork(id: ArtworkId): Promise<HTMLImageElement> {
  let image = decodedArtworks.get(id);
  if (image === undefined) {
    image = decodeImage(ARTWORK_SOURCE[id]);
    decodedArtworks.set(id, image);
    image.catch(() => decodedArtworks.delete(id));
  }
  return image;
}

/** The part of a place a `w` x `h` box shows, as fractions of the picture. */
export function apertureRegion(
  place: PlaceRef,
  w: number,
  h: number,
  width: number,
  f: readonly [number, number],
): { u: number; v: number; uw: number; vh: number } {
  const aspect = place.kind === "artwork" ? ARTWORK_ASPECT : SCENE_ASPECT;
  const box = frameBox(aspect, w, h, width, f);
  return { u: -box.x / box.W, v: -box.y / box.H, uw: w / box.W, vh: h / box.H };
}

/** The aperture's bitmap at `w` x `h` CSS px and pixel ratio `dpr` (shared, bounded). */
export function apertureBitmap(
  place: PlaceRef,
  w: number,
  h: number,
  width: number,
  f: readonly [number, number],
  dpr: number,
): Promise<ImageBitmap> {
  const key = `${placeKey(place)}|${w}x${h}|${width.toFixed(1)}|${f[0]},${f[1]}@${dpr}`;
  const cached = bitmaps.get(key);
  if (cached !== undefined) {
    bitmaps.delete(key);
    bitmaps.set(key, cached);
    return cached;
  }
  const region = apertureRegion(place, w, h, width, f);
  const pw = Math.max(1, Math.round(w * dpr));
  const ph = Math.max(1, Math.round(h * dpr));
  const made =
    place.kind === "artwork"
      ? decodedArtwork(place.id).then((image) =>
          createImageBitmap(
            image,
            region.u * ARTWORK_SIZE.w,
            region.v * ARTWORK_SIZE.h,
            region.uw * ARTWORK_SIZE.w,
            region.vh * ARTWORK_SIZE.h,
            { resizeWidth: pw, resizeHeight: ph, resizeQuality: "high" },
          ),
        )
      : rasterizeSvg(
          sceneSvg(placeKey(place), { w: pw, h: ph }, {
            x: region.u * SCENE_W,
            y: region.v * SCENE_H,
            w: region.uw * SCENE_W,
            h: region.vh * SCENE_H,
          }),
          pw,
          ph,
        );
  bitmaps.set(key, made);
  made.catch(() => bitmaps.delete(key));
  while (bitmaps.size > CACHE_LIMIT) {
    const oldest = bitmaps.keys().next().value;
    if (oldest === undefined) break;
    const dropped = bitmaps.get(oldest);
    bitmaps.delete(oldest);
    void dropped?.then((bitmap) => bitmap.close(), () => undefined);
  }
  return made;
}

/** Draws `bitmap` into `canvas` at its size, through `filter` when given. */
export function paintAperture(canvas: HTMLCanvasElement, bitmap: ImageBitmap, filter?: string): void {
  if (canvas.width !== bitmap.width) canvas.width = bitmap.width;
  if (canvas.height !== bitmap.height) canvas.height = bitmap.height;
  const ctx = canvas.getContext("2d");
  if (ctx === null) return;
  ctx.clearRect(0, 0, canvas.width, canvas.height);
  if (filter !== undefined) ctx.filter = filter;
  ctx.drawImage(bitmap, 0, 0);
  ctx.filter = "none";
}

/** The inactive lens's softening at pixel ratio `dpr`. */
export function softFilter(dpr: number): string {
  return `blur(${(SOFT_FILTER.blur * dpr).toFixed(2)}px) saturate(${SOFT_FILTER.saturate}) brightness(${SOFT_FILTER.brightness})`;
}

export interface ApertureProps {
  place: PlaceRef;
  /** The aperture's CSS box. */
  w: number;
  h: number;
  /** The image's CSS width and its focal point (the mockup's framing). */
  width: number;
  f: readonly [number, number];
  /** Also bake the softened copy (a lens out of focus until hover or current). */
  soft?: boolean;
  /** The canvases' part names. */
  part?: string;
}

/** A place through an aperture: the sharp picture, and the soft one under it when asked for. */
export function Aperture({ place, w, h, width, f, soft = false, part = "picture" }: ApertureProps) {
  const sharp = useRef<HTMLCanvasElement>(null);
  const softened = useRef<HTMLCanvasElement>(null);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const key = `${placeKey(place)}|${w}|${h}|${width}|${f[0]}|${f[1]}|${dpr}|${soft ? 1 : 0}`;
  useEffect(() => {
    let current = true;
    void apertureBitmap(place, w, h, width, f, dpr).then(
      (bitmap) => {
        if (!current) return;
        if (sharp.current !== null) paintAperture(sharp.current, bitmap);
        if (softened.current !== null) paintAperture(softened.current, bitmap, softFilter(dpr));
      },
      () => undefined,
    );
    return () => {
      current = false;
    };
    // `key` names every input (the framing tuple is a new array on every render).
  }, [key]);
  return (
    <>
      {soft && <canvas ref={softened} {...anatomyProps("canvas", {
"data-scope": "lens-aperture",
"data-part": `${part}-soft`,
"aria-hidden": "true"
})} />}
      <canvas ref={sharp} {...anatomyProps("canvas", {
"data-scope": "lens-aperture",
"data-part": part,
"aria-hidden": "true"
})} />
    </>
  );
}

/** How far a drifting picture pans each way (`drift`: 10 px), inside its 12 px bleed. */
const DRIFT_PX = 10;
const DRIFT_BLEED = 12;
/** A new box is framed once it stops resizing. */
const SETTLE_MS = 150;

export interface FittedApertureProps {
  place: PlaceRef;
  /** The framing for a `w` x `h` box: the image's width and focal point. */
  framing(w: number, h: number): { width: number; f: readonly [number, number] };
  /** Pans slowly (the mockup's 44 s `drift`, ambient). */
  drift?: boolean;
}

/**
 * A place through an aperture that fills its box, whatever the box's size:
 * framed once the box settles (the old picture stays meanwhile), drifting
 * 10 px each way inside a 12 px bleed when asked (the mockup's `.window__img`).
 */
export function FittedAperture({ place, framing, drift = false }: FittedApertureProps) {
  const root = useRef<HTMLSpanElement>(null);
  const pan = useRef<HTMLSpanElement>(null);
  const [box, setBox] = useState<{ w: number; h: number } | null>(null);
  useEffect(() => {
    const element = root.current;
    if (element === null) return undefined;
    let timer = 0;
    let first = true;
    const observer = new ResizeObserver(([entry]) => {
      const rect = entry?.contentRect;
      if (rect === undefined || rect.width <= 0 || rect.height <= 0) return;
      const next = { w: Math.round(rect.width), h: Math.round(rect.height) };
      window.clearTimeout(timer);
      const apply = () => setBox((current) => (current !== null && current.w === next.w && current.h === next.h ? current : next));
      if (first) apply();
      else timer = window.setTimeout(apply, SETTLE_MS);
      first = false;
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
      window.clearTimeout(timer);
    };
  }, []);
  useAmbientLoop("drift", pan, (element) =>
    drift
      ? [
          element.animate(
            [
              { transform: "translateX(0)", offset: 0 },
              { transform: `translateX(${DRIFT_PX}px)`, offset: 0.25 },
              { transform: `translateX(${-DRIFT_PX}px)`, offset: 0.75 },
              { transform: "translateX(0)", offset: 1 },
            ],
            { duration: DRIFT_MS, iterations: Infinity, easing: "linear" },
          ),
        ]
      : [],
  );
  const bleed = drift ? DRIFT_BLEED : 0;
  const picture = box === null ? null : framing(box.w + 2 * bleed, box.h);
  return (
    <span ref={root} data-scope="lens-aperture" data-part="fit" className="hub-has-scope hub-scope-lens-aperture hub-has-part hub-part-fit">
      <span ref={pan} data-scope="lens-aperture" data-part="pan" data-drift={drift ? "" : undefined} className="hub-has-scope hub-scope-lens-aperture hub-has-part hub-part-pan">
        {box !== null && picture !== null && (
          <Aperture place={place} w={box.w + 2 * bleed} h={box.h} width={picture.width} f={picture.f} />
        )}
      </span>
    </span>
  );
}
