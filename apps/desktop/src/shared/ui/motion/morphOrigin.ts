// Where a surface grows from (design-system 5.2, M1/M2): the control the reader pressed to open
// it -- a side panel out of its header button, a sheet or a dialog out of the row or button that
// opened it -- and back into it on close. The shell records presses (pointer, Enter, Space) once
// for the document, since a pressed button does not keep focus in every webview (WebKit), and a
// surface reads the newest press it accepts within a short window. Nothing is stored past the
// last few presses, and nothing here moves: `boxFlip` only computes the transforms.

import { cubicBezier } from "./sampleCurve";

const PRESSABLE = 'button, [role="button"], a[href], [role="menuitem"], [role="option"], [role="tab"], [role="link"]';
/** A press older than this opened nothing on screen now. */
export const MORPH_PRESS_WINDOW_MS = 1_000;
const KEPT = 6;

interface Press {
  element: Element;
  at: number;
}

const presses: Press[] = [];

function note(target: EventTarget | null): void {
  if (!(target instanceof Element)) return;
  const element = target.closest(PRESSABLE);
  if (element === null) return;
  presses.unshift({ element, at: performance.now() });
  presses.length = Math.min(presses.length, KEPT);
}

/** Records the document's presses until the returned call (the shell, once). */
export function trackMorphPresses(doc: Document): () => void {
  const onPointer = (event: PointerEvent) => note(event.target);
  const onKey = (event: KeyboardEvent) => {
    if (event.key === "Enter" || event.key === " ") note(event.target);
  };
  doc.addEventListener("pointerdown", onPointer, true);
  doc.addEventListener("keydown", onKey, true);
  return () => {
    doc.removeEventListener("pointerdown", onPointer, true);
    doc.removeEventListener("keydown", onKey, true);
    presses.length = 0;
  };
}

function shown(element: Element): boolean {
  if (!element.isConnected || element.closest("[inert], [hidden]") !== null) return false;
  const box = element.getBoundingClientRect();
  return box.width > 0 && box.height > 0;
}

/**
 * The newest control pressed within `windowMs` that `accept` takes and that is still on screen;
 * `windowMs` Infinity reads the newest such press at all (a panel closing back into its button).
 */
export function recentPress(
  accept: (element: Element) => boolean = () => true,
  windowMs = MORPH_PRESS_WINDOW_MS,
): Element | null {
  const now = performance.now();
  for (const press of presses) {
    if (now - press.at > windowMs) break;
    if (accept(press.element) && shown(press.element)) return press.element;
  }
  return null;
}

export interface MorphBox {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface MorphOffset {
  x: number;
  y: number;
}

/**
 * Whether a content layer at `box` is anchored to its region's end edge (at `region`): it sits past
 * the region's middle, as a header's tools and a composer's buttons do. Centred and start-anchored
 * content holds its place instead.
 */
export function endAnchored(box: MorphBox, region: MorphBox): boolean {
  return box.width < region.width * 0.9 && box.left + box.width / 2 > region.left + region.width / 2 + 1;
}

/** Whether a content layer sits in its region's lower half: a footer's controls ride the end edge. */
export function bottomAnchored(box: MorphBox, region: MorphBox): boolean {
  return box.top + box.height / 2 > region.top + region.height / 2 + 1;
}

const round = (value: number) => Math.round(value * 10_000) / 10_000;

/**
 * A box's FLIP from `first` to `last` (viewport pixels; `zoom` turns them into the root's own) at
 * eased progress 0 (first) to 1 (last), as compositor transforms about top-left corners: `frame`
 * moves and scales the box; `hold` is the counter transform that keeps a child at `offset` (its
 * place in the last box) exactly where the last layout puts it on screen, so the frame's edges
 * move around still content; `carry` keeps that child at its own size inside the moving frame,
 * so the content travels with the frame without stretching, clipped to it where the frame hides
 * its overflow; `ride` keeps a child anchored to the end edge at its distance from that edge. A
 * surface grows out of a control (frame from the control's box, carried content) without a
 * clip-path, which this webview animates on the main thread.
 */
export function boxFlip(first: MorphBox, last: MorphBox, zoom = 1) {
  const scale = zoom > 0 ? zoom : 1;
  const sx0 = last.width > 0 ? Math.max(0.01, first.width / last.width) : 1;
  const sy0 = last.height > 0 ? Math.max(0.01, first.height / last.height) : 1;
  const tx0 = (first.left - last.left) / scale;
  const ty0 = (first.top - last.top) / scale;
  const at = (value: number) => ({
    x: tx0 * (1 - value),
    y: ty0 * (1 - value),
    sx: sx0 + (1 - sx0) * value,
    sy: sy0 + (1 - sy0) * value,
  });
  return {
    frame(value: number): string {
      const f = at(value);
      return `translate(${round(f.x)}px, ${round(f.y)}px) scale(${round(f.sx)}, ${round(f.sy)})`;
    },
    hold(value: number, offset: MorphOffset): string {
      const f = at(value);
      const x = (offset.x * (1 - f.sx) - f.x) / f.sx;
      const y = (offset.y * (1 - f.sy) - f.y) / f.sy;
      return `translate(${round(x)}px, ${round(y)}px) scale(${round(1 / f.sx)}, ${round(1 / f.sy)})`;
    },
    /**
     * As `hold`, for a child anchored to the box's end edge (a header's actions, a composer's
     * buttons): it keeps its distance to that edge instead of its last place, so it rides the edge
     * as the frame resizes -- never waiting outside a widening frame's clip, never left where a
     * narrowing frame no longer reaches. `width` is the last box's width in the root's pixels.
     */
    ride(value: number, offset: MorphOffset, width: number): string {
      const f = at(value);
      const x = ((f.sx - 1) * (width - offset.x)) / f.sx;
      const y = (offset.y * (1 - f.sy) - f.y) / f.sy;
      return `translate(${round(x)}px, ${round(y)}px) scale(${round(1 / f.sx)}, ${round(1 / f.sy)})`;
    },
    /**
     * As `ride`, on whichever edges the child belongs to: `x` keeps a header's actions at their
     * distance to the frame's end edge; `y` keeps a header at its distance to the frame's start,
     * or a footer at its distance to the end, as the frame grows or shrinks in both axes. The
     * child's own size and the chosen edge's distance stay constant.
     */
    edge(value: number, offset: MorphOffset, width: number, height: number,
      x: "start" | "end", y: "start" | "end"): string {
      const f = at(value);
      const tx = x === "end" ? ((f.sx - 1) * (width - offset.x)) / f.sx : offset.x * (1 / f.sx - 1);
      const ty = y === "end" ? ((f.sy - 1) * (height - offset.y)) / f.sy : offset.y * (1 / f.sy - 1);
      return `translate(${round(tx)}px, ${round(ty)}px) scale(${round(1 / f.sx)}, ${round(1 / f.sy)})`;
    },
    carry(value: number, offset: MorphOffset): string {
      const f = at(value);
      return `translate(${round(offset.x * (1 / f.sx - 1))}px, ${round(offset.y * (1 / f.sy - 1))}px) scale(${round(1 / f.sx)}, ${round(1 / f.sy)})`;
    },
  };
}

/** A look's easing token as a progress function: its cubic-bezier, else linear. */
export function easingCurve(easing: string): (t: number) => number {
  const match = /cubic-bezier\(([^)]+)\)/u.exec(easing);
  const values = match?.[1]?.split(",").map((part) => Number.parseFloat(part));
  if (values === undefined || values.length !== 4 || values.some((value) => !Number.isFinite(value))) return (t) => t;
  const [x1 = 0, y1 = 0, x2 = 1, y2 = 1] = values;
  return cubicBezier(x1, y1, x2, y2);
}

/** A grown surface fades in over the first part of its growth, and out over the last of its shrink. */
export function morphOpacity(value: number): number {
  return round(Math.min(1, Math.max(0, value / 0.45)));
}
