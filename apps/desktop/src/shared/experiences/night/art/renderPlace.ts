// Night Transit places (design-system 4.2, 11.6): how a Space's catalog
// picture sits in a box and is painted into a region.
//
// - Framing: `<Place id focus zoom lite/>` of the mockup, `placeBox`.
// - The artworks' life layers (beacons and light trails) in the art's box.
// - `paintCatalogRegion`: any region of a catalog image, softened when it is
//   a full-size picture of a softened set.
//
// No words are drawn. Raw colours are allowed in this module (plan 6.6).

import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { catalogBitmap, withCatalogImage } from "../../../ui/art/catalogImages";
import { CATALOG_SIZE, SET_SOFTENED, SOFTEN_CSS_PX, catalogImage, type CatalogImageId } from "../../../ui/art/catalogModel";
import { releaseBakeSurface } from "../../../ui/portal/bakeSurfaceScope";

// ---------------------------------------------------------------------------
// Framing: `<Place id focus zoom lite/>` of the mockup.

/** The artworks' aspect (2944 x 1648). */
export const PLACE_ASPECT = CATALOG_SIZE.w/CATALOG_SIZE.h;

export interface Framing {
  /** Focus point in fractions of the art. */
  fx: number;
  fy: number;
  zoom: number;
}

export type FramingUse = "world" | "port" | "banner" | "stage" | "onboarding";

const CENTRED: Framing = { fx: 0.5, fy: 0.5, zoom: 1 };

export function framingOf(_place:PlaceRef,_use:FramingUse):Framing {return CENTRED;}

/** The art canvas inside a `w` x `h` box: it keeps the art's aspect, covers the box and centres the focus, clamped. */
export function placeBox(w: number, h: number, framing: Framing): { left: number; top: number; width: number; height: number } {
  const height = Math.max(h, w / PLACE_ASPECT) * framing.zoom;
  const width = height * PLACE_ASPECT;
  const clamp = (value: number, min: number) => Math.min(0, Math.max(min, value));
  return {
    left: clamp(w / 2 - framing.fx * width, w - width),
    top: clamp(h / 2 - framing.fy * height, h - height),
    width,
    height,
  };
}

// ---------------------------------------------------------------------------
// The artworks' life layers (beacons and light trails), in the art's box.

export interface Trail {
  /** A quadratic path in a 100 x 56 box: start, control, end. */
  from: readonly [number, number];
  control: readonly [number, number];
  to: readonly [number, number];
  /** The dash length in path units (the path is 100 long). */
  len: number;
  /** Seconds per run and the run's offset. */
  dur: number;
  delay: number;
  color: string;
  /** Stroke width in box units. */
  width: number;
}

export interface PlaceLife {
  /** Beacons at (x %, y %) of the art. */
  beacons: readonly (readonly [number, number])[];
  trails: readonly Trail[];
}

/** The beacon lamp and the trails' glow (the mockup's `.place__beacon`, `.place__life`). */
export const LIFE_COLORS = {
  beacon: "#ff4a4a",
  beaconGlow: "0 0 5px 1px rgba(255,70,70,.9), 0 0 14px 4px rgba(255,60,60,.4)",
  trailGlow: "0 0 2px rgba(255,220,170,.95), 0 0 6px rgba(255,170,90,.5)",
  placeBackground: "#04060e",
} as const;

// ---------------------------------------------------------------------------
// Catalog regions borrow the URL-keyed master only through their snapshot lifetime.
type Ctx=CanvasRenderingContext2D;
function surface(width:number,height:number):{canvas:HTMLCanvasElement;ctx:Ctx} {
  const canvas=document.createElement("canvas");canvas.width=Math.max(1,Math.round(width));canvas.height=Math.max(1,Math.round(height));
  const ctx=canvas.getContext("2d");if(ctx===null){releaseBakeSurface(canvas);throw new Error("No 2D canvas");}return {canvas,ctx};
}

/** The art canvas inside a region, in the region's CSS px. */
export interface ArtRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** A region of a place: the region's CSS size, where the art sits in it, and its pixel ratio. */
export interface RegionSpec {
  w: number;
  h: number;
  art: ArtRect;
  dpr: number;
}

function regionSurface(region: RegionSpec, make: typeof surface = surface): { canvas: HTMLCanvasElement; ctx: Ctx } {
  const target = make(region.w * region.dpr, region.h * region.dpr);
  try {
    target.ctx.scale(target.canvas.width / region.w, target.canvas.height / region.h);
    return target;
  } catch (error) {
    releaseBakeSurface(target.canvas);
    throw error;
  }
}

/**
 * Owner-authored images need no legacy lamp/grid/mask grade. A region larger than 320 x 180 device
 * px of a softened set is a full-size picture: it is drawn from a bitmap blurred once at decode.
 * Returned backing belongs to the consumer.
 */
export async function paintCatalogRegion(id:CatalogImageId,region:RegionSpec):Promise<HTMLCanvasElement> {
  const {canvas,ctx}=regionSurface(region);const {art}=region;
  const small=region.w*region.dpr<=320&&region.h*region.dpr<=180;
  try {
    if(small||!SET_SOFTENED[catalogImage(id).set]) {
      await withCatalogImage(id,(image)=>ctx.drawImage(image,art.left,art.top,art.width,art.height),small);
    } else {
      const bitmap=await catalogBitmap(id,art.width*region.dpr,art.height*region.dpr,SOFTEN_CSS_PX*region.dpr);
      try {ctx.drawImage(bitmap,art.left,art.top,art.width,art.height);} finally {bitmap.close();}
    }
    return canvas;
  } catch(error){releaseBakeSurface(canvas);throw error;}
}
