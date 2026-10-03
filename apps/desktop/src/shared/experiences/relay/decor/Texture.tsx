// Relay's static textures (design-system 4.6, 2.7): scanlines, grain and
// the hazard stripes, all static, plus the seeded barcode the chrome wears
// (the door column's foot, the channel origin, the portal's progress bar,
// and through the Texture slot's `barcode` kind, the screens' own) and the
// cover-crop drawing of a place's world bitmap (place card, doors).
// Scanlines and hazard stripes are CSS gradients of the skin; grain is an
// inline noise filter tile drawn once at low alpha in normal blend. All of
// it is decoration (`data-decor`, `aria-hidden`), hidden in forced colours.

import { useId } from "react";

import type { DecorSlotProps } from "../../../theme/decorSlots";
import { fnv1a32, mulberry32 } from "../../../ui/art/seed";
import { textures } from "../../../ui/portal/textureCache";

/**
 * Draws a world texture into `canvas` at its CSS box, cropped to cover a
 * frame (anchored at `focusX` and `focusY` of the spare width and height,
 * like CSS `background-position`). The frame is the canvas's own box unless
 * `frame` names a larger one (CSS px) whose top start corner the canvas
 * shows at the canvas's width, as a place card shows the portal's picture.
 * Returns false while the texture is missing.
 */
export function drawCover(
  canvas: HTMLCanvasElement,
  key: string,
  focusX = 0.5,
  focusY = 0.36,
  frame?: { w: number; h: number },
): boolean {
  const bitmap = textures.get(key);
  if (bitmap === null) return false;
  const box = canvas.getBoundingClientRect();
  const dpr = window.devicePixelRatio || 1;
  const width = Math.max(1, Math.round(box.width * dpr));
  const height = Math.max(1, Math.round(box.height * dpr));
  if (canvas.width !== width) canvas.width = width;
  if (canvas.height !== height) canvas.height = height;
  const context = canvas.getContext("2d");
  if (context === null) return false;
  const k = frame === undefined || frame.w <= 0 ? 1 : width / frame.w;
  const frameW = frame === undefined || frame.w <= 0 ? width : frame.w * k;
  const frameH = frame === undefined || frame.w <= 0 ? height : frame.h * k;
  const scale = Math.max(frameW / bitmap.width, frameH / bitmap.height);
  const w = bitmap.width * scale;
  const h = bitmap.height * scale;
  return textures.draw(key, context, { x: (frameW - w) * focusX, y: (frameH - h) * focusY, w, h });
}

/** The bars of a seeded barcode (the mockup's `barcode`): `[x, width]` pairs across `width`. */
export function barcodeBars(seed: string, width: number): Array<[number, number]> {
  const random = mulberry32(fnv1a32(seed));
  const bars: Array<[number, number]> = [];
  let x = 0;
  while (x < width) {
    const bar = 1 + Math.floor(random() * 3);
    if (x + bar > width) break;
    bars.push([x, bar]);
    x += bar + 1 + Math.floor(random() * 2.2);
  }
  return bars;
}

/** A seeded barcode in `currentColor`, crisp at every scale. */
export function Barcode({ seed, width, height }: { seed: string; width: number; height: number }) {
  const d = barcodeBars(seed, width)
    .map(([x, bar]) => `M${x} 0h${bar}v${height}h${-bar}Z`)
    .join("");
  return (
    <svg
      data-scope="relay-barcode"
      data-part="root"
      width={width}
      height={height}
      viewBox={`0 0 ${width} ${height}`}
      shapeRendering="crispEdges"
      aria-hidden="true"
      focusable="false"
      className="hub-has-scope hub-scope-relay-barcode hub-has-part hub-part-root"
    >
      <path d={d} fill="currentColor" />
    </svg>
  );
}

export function Texture(props: DecorSlotProps["Texture"]) {
  const filter = `relay-grain-${useId().replace(/[^a-zA-Z0-9_-]/g, "")}`;
  if (props.kind === "barcode") return <Barcode seed={props.seed} width={props.width} height={props.height} />;
  if (props.kind === "grain") {
    return (
      <svg data-scope="relay-texture" data-part="root" data-kind="grain" data-decor="" aria-hidden="true" focusable="false"
        className="hub-has-scope hub-scope-relay-texture hub-has-part hub-part-root"
      >
        <filter id={filter}>
          <feTurbulence type="fractalNoise" baseFrequency="0.85" numOctaves={2} stitchTiles="stitch" />
          <feColorMatrix values="0 0 0 0 0  0 0 0 0 0  0 0 0 0 0  0 0 0 0.7 0" />
        </filter>
        <rect width="100%" height="100%" filter={`url(#${filter})`} />
      </svg>
    );
  }
  return <span data-scope="relay-texture" data-part="root" data-kind={props.kind} data-decor="" aria-hidden="true"
    className="hub-has-scope hub-scope-relay-texture hub-has-part hub-part-root"
  />;
}
