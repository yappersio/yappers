// Aperture's bokeh (design-system 4.3; the mockup's `BOKEH`, `bokehHtml`):
// out-of-focus highlights, each a flat disc with a faint brighter rim and a
// soft edge, drawn once into a canvas (the voice stage's backdrop and the
// portal's bokeh bitmap), never as live layers. Raw colours are allowed in
// this module (plan 6.6).

/** `[left, top, radius, colour, opacity]` in CSS px from the box's top-left corner. */
export type BokehDisc = readonly [x: number, y: number, r: number, colour: "cream" | "sky" | "terra", opacity: number];

/** The voice stage's discs (`BOKEH`). */
export const STAGE_BOKEH: readonly BokehDisc[] = [
  [40, 40, 110, "cream", 0.8],
  [690, 20, 70, "cream", 0.7],
  [760, 470, 120, "terra", 0.45],
  [-30, 470, 130, "sky", 0.5],
  [420, 540, 60, "cream", 0.7],
  [300, 330, 34, "terra", 0.4],
  [610, 250, 40, "cream", 0.6],
];

/** The portal's discs of the old place drifting out of focus (`pBokeh`), at 1440 x 900. */
export const PORTAL_BOKEH: readonly BokehDisc[] = [
  [110, 110, 74, "cream", 0.9],
  [1170, 96, 98, "sky", 0.5],
  [1256, 560, 62, "terra", 0.38],
  [120, 590, 112, "sky", 0.42],
  [930, 34, 40, "cream", 0.9],
  [460, 770, 46, "cream", 0.9],
  [1060, 700, 78, "sky", 0.42],
  [26, 372, 44, "terra", 0.34],
  [1336, 322, 36, "cream", 0.9],
  [640, 12, 30, "terra", 0.3],
];

/** `BOKEH_C`. */
const RGB: Readonly<Record<BokehDisc[3], string>> = { cream: "255,244,222", sky: "140,178,238", terra: "232,132,100" };

type Context2D = CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D;

/**
 * Draws `discs` at `scale` device px per CSS px (and `sx`, `sy` for a box
 * stretched unevenly), each blurred by `blur` CSS px, composited by `mode`.
 */
export function drawBokeh(
  ctx: Context2D,
  discs: readonly BokehDisc[],
  scale: { x: number; y: number },
  blur: number,
  mode: GlobalCompositeOperation,
): void {
  ctx.save();
  ctx.globalCompositeOperation = mode;
  ctx.filter = `blur(${(blur * Math.min(scale.x, scale.y)).toFixed(2)}px)`;
  for (const [x, y, r, colour, opacity] of discs) {
    const cx = (x + r) * scale.x;
    const cy = (y + r) * scale.y;
    const radius = r * Math.min(scale.x, scale.y);
    // `radial-gradient(circle, ...)` reaches the box's corner: its 70.5 % is the disc's edge.
    const reach = radius * Math.SQRT2;
    const gradient = ctx.createRadialGradient(cx, cy, 0, cx, cy, reach);
    const rgb = RGB[colour];
    gradient.addColorStop(0, `rgba(${rgb},0.34)`);
    gradient.addColorStop(0.58, `rgba(${rgb},0.34)`);
    gradient.addColorStop(0.66, `rgba(${rgb},0.46)`);
    gradient.addColorStop(0.705, `rgba(${rgb},0)`);
    gradient.addColorStop(1, `rgba(${rgb},0)`);
    ctx.globalAlpha = opacity;
    ctx.fillStyle = gradient;
    ctx.beginPath();
    ctx.arc(cx, cy, radius * 1.05, 0, Math.PI * 2);
    ctx.fill();
  }
  ctx.restore();
}
