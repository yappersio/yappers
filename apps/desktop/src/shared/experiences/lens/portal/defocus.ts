// The Space being left, out of focus (design-system 4.3 "Portal"; the
// mockup's `ui.style.filter = blur(11px) saturate(.88)` over the old UI).
// A live filter on the shell would repaint every frame, so the defocused
// picture is drawn once, at Prepare, from what is on screen: the frame
// colour, every opaque surface the regions show (the sheet, the raised rows,
// the composer, the chips) with its radius, every picture (the lenses, the
// header window, the avatars) and every run of text as a bar of its own ink
// (at 11 px of blur, a line of text is exactly that). The canvas is blurred
// once, at a quarter of the window's pixels; the veil (`.p-veil`) and the
// bokeh of the old place (`pBokeh`) are drawn over it, so the Space being
// left is one layer, which fades in over the live regions and steps back.
// It reaches past the window by `DEFOCUS_MARGIN` on every side, in the frame
// colour, so it still covers the window at its smallest. Reading the layout
// here is allowed: Prepare runs before the click, never inside a commit or a
// frame.

import { PORTAL_BOKEH, drawBokeh } from "../art/bokeh";
import { releaseBakeSurface } from "../../../ui/portal/bakeSurfaceScope";

/** How many elements and text runs a snapshot visits at most (a very long page is cut short). */
const ELEMENT_LIMIT = 2_500;
/** Text covers about this much of its line box. */
const INK_COVERAGE = 0.42;
/** The snapshot's resolution against the window's CSS pixels. */
export const DEFOCUS_SCALE = 0.25;
/** `blur(11px) saturate(.88)`: the defocus at the end of its ramp. */
const BLUR_PX = 11;
const SATURATE = 0.88;
/** The picture's reach past the window, as a fraction of its size (it steps back to 0.955). */
export const DEFOCUS_MARGIN = 0.03;
/** `pBokeh .bokeh`: `filter: blur(2px)`. */
const BOKEH_BLUR = 2;

function parseAlpha(colour: string): number {
  const match = /rgba?\(([^)]+)\)/.exec(colour);
  if (match === null) return colour === "transparent" ? 0 : 1;
  const parts = match[1].split(/[\s,/]+/).filter((part) => part.length > 0);
  return parts.length >= 4 ? Number.parseFloat(parts[3]) : 1;
}

type Box = { l: number; t: number; r: number; b: number };

function intersect(a: Box, b: Box): Box {
  return { l: Math.max(a.l, b.l), t: Math.max(a.t, b.t), r: Math.min(a.r, b.r), b: Math.min(a.b, b.b) };
}

function visibleRect(rect: DOMRect, viewport: { w: number; h: number }): boolean {
  return rect.width > 0.5 && rect.height > 0.5 && rect.right > 0 && rect.bottom > 0 && rect.left < viewport.w && rect.top < viewport.h;
}

/**
 * Draws the defocused picture of `roots` (the regions and the title band)
 * over `background`, with the veil in `veilFrame` (an `r,g,b` triple, the
 * frame colour) and the bokeh over it, into a canvas of the window's size
 * plus its margins, at `DEFOCUS_SCALE`. `zoom` converts the layout's
 * rectangles to the window's CSS pixels.
 */
export function defocusSnapshot(
  doc: Document,
  roots: readonly Element[],
  background: string,
  veilFrame: string,
  viewport: { w: number; h: number },
  zoom: number,
): HTMLCanvasElement {
  const canvas = doc.createElement("canvas");
  const width = Math.max(1, Math.round(viewport.w * DEFOCUS_SCALE));
  const height = Math.max(1, Math.round(viewport.h * DEFOCUS_SCALE));
  const sharp = new OffscreenCanvas(width, height);
  let returned = false;
  try {
  const ctx = sharp.getContext("2d");
  if (ctx === null) {
    returned = true;
    return canvas;
  }
  const k = DEFOCUS_SCALE / zoom;
  ctx.fillStyle = background;
  ctx.fillRect(0, 0, width, height);
  let visited = 0;
  const view = doc.defaultView;
  const screen: Box = { l: 0, t: 0, r: viewport.w * zoom, b: viewport.h * zoom };
  // What each element's scrolling or clipping ancestors let show (a scrolled-away row stays away).
  const clips = new Map<Element, Box>();
  const clipOf = (element: Element | null): Box => {
    if (element === null || view === null) return screen;
    const known = clips.get(element);
    if (known !== undefined) return known;
    let clip = clipOf(element.parentElement);
    const style = view.getComputedStyle(element);
    if (style.overflowX !== "visible" || style.overflowY !== "visible") {
      const rect = element.getBoundingClientRect();
      clip = intersect(clip, { l: rect.left, t: rect.top, r: rect.right, b: rect.bottom });
    }
    clips.set(element, clip);
    return clip;
  };
  const clipTo = (box: Box): boolean => {
    if (box.r <= box.l || box.b <= box.t) return false;
    ctx.save();
    ctx.beginPath();
    ctx.rect(box.l * k, box.t * k, (box.r - box.l) * k, (box.b - box.t) * k);
    ctx.clip();
    return true;
  };
  const paintElement = (element: Element) => {
    if (view === null) return;
    const style = view.getComputedStyle(element);
    if (style.visibility === "hidden" || style.display === "none" || Number.parseFloat(style.opacity) === 0) return;
    const rect = element.getBoundingClientRect();
    if (!visibleRect(rect, { w: viewport.w * zoom, h: viewport.h * zoom })) return;
    if (!clipTo(clipOf(element.parentElement))) return;
    const x = rect.left * k;
    const y = rect.top * k;
    const w = rect.width * k;
    const h = rect.height * k;
    if (parseAlpha(style.backgroundColor) > 0.05) {
      ctx.fillStyle = style.backgroundColor;
      ctx.beginPath();
      ctx.roundRect(x, y, w, h, Math.min(w / 2, h / 2, (Number.parseFloat(style.borderTopLeftRadius) || 0) * k));
      ctx.fill();
    }
    if (element instanceof HTMLCanvasElement || element instanceof HTMLImageElement) {
      if ((element instanceof HTMLImageElement && !element.complete) || element.width === 0 || element.height === 0) {
        ctx.restore();
        return;
      }
      ctx.save();
      ctx.beginPath();
      ctx.roundRect(x, y, w, h, Math.min(w / 2, h / 2, (Number.parseFloat(style.borderTopLeftRadius) || 0) * k));
      ctx.clip();
      try {
        ctx.drawImage(element, x, y, w, h);
      } catch {
        // A picture the canvas may not read is left out.
      }
      ctx.restore();
    }
    ctx.restore();
  };
  for (const root of roots) {
    const walker = doc.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
    for (let node: Node | null = walker.currentNode; node !== null && visited < ELEMENT_LIMIT; node = walker.nextNode()) {
      visited += 1;
      if (node.nodeType === Node.ELEMENT_NODE) {
        const element = node as Element;
        if (element.closest("[inert]") !== null) continue;
        paintElement(element);
        continue;
      }
      const text = node.textContent ?? "";
      const parent = node.parentElement;
      if (text.trim().length === 0 || parent === null || view === null) continue;
      const style = view.getComputedStyle(parent);
      if (style.visibility === "hidden" || Number.parseFloat(style.opacity) === 0) continue;
      const range = doc.createRange();
      range.selectNodeContents(node);
      if (!clipTo(clipOf(parent))) continue;
      ctx.fillStyle = style.color;
      ctx.globalAlpha = INK_COVERAGE;
      for (const line of range.getClientRects()) {
        if (!visibleRect(line, { w: viewport.w * zoom, h: viewport.h * zoom })) continue;
        const inset = line.height * 0.22;
        ctx.fillRect(line.left * k, (line.top + inset) * k, line.width * k, (line.height - 2 * inset) * k);
      }
      ctx.globalAlpha = 1;
      ctx.restore();
    }
  }
  const mx = Math.round(width * DEFOCUS_MARGIN);
  const my = Math.round(height * DEFOCUS_MARGIN);
  canvas.width = width + 2 * mx;
  canvas.height = height + 2 * my;
  const out = canvas.getContext("2d");
  if (out === null) {
    returned = true;
    return canvas;
  }
  // The blur's reach pulls the edges in: the frame colour first, so they stay the frame's.
  out.fillStyle = background;
  out.fillRect(0, 0, canvas.width, canvas.height);
  out.translate(mx, my);
  out.filter = `blur(${(BLUR_PX * DEFOCUS_SCALE).toFixed(2)}px) saturate(${SATURATE})`;
  out.drawImage(sharp, 0, 0);
  out.filter = "none";
  // `.p-veil`: the frame colour at 28 to 42 %, darkening towards the edges (75 % x 80 % at 50 % 48 %).
  out.save();
  out.translate(width / 2, height * 0.48);
  out.scale(width * 0.75, height * 0.8);
  const veil = out.createRadialGradient(0, 0, 0, 0, 0, 1);
  veil.addColorStop(0, `rgba(${veilFrame},.28)`);
  veil.addColorStop(0.6, `rgba(${veilFrame},.42)`);
  veil.addColorStop(1, "rgba(26,29,40,.20)");
  out.fillStyle = veil;
  out.fillRect(-4, -4, 8, 8);
  out.restore();
  const scale = { x: width / viewport.w, y: height / viewport.h };
  // `pBokeh` is placed for 1440 x 900: the discs keep their size and their place in the window.
  const discs = PORTAL_BOKEH.map(
    ([x, y, r, colour, opacity]) => [(x * viewport.w) / 1_440, (y * viewport.h) / 900, r, colour, opacity] as const,
  );
  drawBokeh(out, discs, scale, BOKEH_BLUR, "source-over");
  returned = true;
  return canvas;
  } finally {
    // The returned DOM canvas is the live portal layer; only its sharp scratch is ours to release.
    releaseBakeSurface(sharp);
    if (!returned) releaseBakeSurface(canvas);
  }
}
