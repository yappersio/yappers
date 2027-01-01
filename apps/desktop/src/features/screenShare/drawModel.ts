// Drawing on a shared screen, the pure parts (`crates/hub-app/.../screen_share/draw.rs` holds the
// rules): the palette, the viewer's Draw button, where a pointer lands on the shared frame, how a
// stroke is cut into batches, and how a stroke fades. Nothing here touches the DOM or the host.

import { DRAW_BATCH_MAX_POINTS, type DrawStatus } from "../../bridge/screenShareBridge";

/**
 * The sharer gives each drawer one of these by index. Keep in step with `PALETTE` in
 * `public/draw-overlay.js`, the sharer's overlay page.
 */
export const DRAW_PALETTE = [
  "#ff4d4f", "#40a9ff", "#73d13d", "#ffc53d", "#b37feb", "#ff85c0", "#36cfc9", "#ffffff",
] as const;

/** The colour of palette index `color`. */
export function drawColor(color: number): string {
  return DRAW_PALETTE[color] ?? DRAW_PALETTE[0];
}

/** The line width every drawer uses, in thousandths of the frame's height. */
export const DRAW_WIDTH = 4;
/** A stroke shows whole this long after its last point, then fades. */
export const DRAW_SHOWN_MS = 2_400;
export const DRAW_FADE_MS = 600;
/** How long after a no the viewer waits before it may ask again (the host's rule). */
export const DRAW_ASK_AGAIN_MS = 10_000;
/** A pointer's points go out at most this often while it draws. */
export const DRAW_FLUSH_MS = 50;
const SCALE = 65_535;

/** The viewer's own drawing on one watched screen. */
export interface ViewerDraw {
  status: "idle" | "asked" | "drawing";
  /** Palette index while drawing. */
  color: number;
  /** When the viewer may ask again after a no, in `Date.now()` milliseconds; 0 for at once. */
  restUntil: number;
  /** The last answer that was a no, for its notice; `null` when there was none or it was seen. */
  refused: Exclude<DrawStatus, "granted"> | null;
}

export const NO_DRAW: ViewerDraw = { status: "idle", color: 0, restUntil: 0, refused: null };

/** The viewer pressed Draw and the host took the request. */
export function drawAsked(draw: ViewerDraw): ViewerDraw {
  return draw.status === "idle" ? { ...draw, status: "asked", refused: null } : draw;
}

/** The publisher answered, or changed its answer. */
export function drawAnswered(_draw: ViewerDraw, status: DrawStatus, color: number, now: number): ViewerDraw {
  if (status === "granted") return { status: "drawing", color, restUntil: 0, refused: null };
  return { status: "idle", color: 0, restUntil: now + DRAW_ASK_AGAIN_MS, refused: status };
}

/** What the Draw button shows and does now. */
export type DrawButton =
  | { kind: "ask"; disabled: boolean }
  | { kind: "asked" }
  | { kind: "drawing" };

export function drawButton(draw: ViewerDraw, now: number): DrawButton {
  switch (draw.status) {
    case "asked":
      return { kind: "asked" };
    case "drawing":
      return { kind: "drawing" };
    case "idle":
      return { kind: "ask", disabled: now < draw.restUntil };
  }
}

/** A box on the page: where a picture is laid out. */
export interface Box {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** Where a `width` x `height` picture shows inside `box` with `object-fit: contain`. */
export function containRect(box: Box, width: number, height: number): Box {
  if (width <= 0 || height <= 0 || box.width <= 0 || box.height <= 0) return box;
  const scale = Math.min(box.width / width, box.height / height);
  const shownWidth = width * scale;
  const shownHeight = height * scale;
  return {
    left: box.left + (box.width - shownWidth) / 2,
    top: box.top + (box.height - shownHeight) / 2,
    width: shownWidth,
    height: shownHeight,
  };
}

/** A page point as frame coordinates `0..=65535`, held to the frame's edges. */
export function framePoint(x: number, y: number, frame: Box): [number, number] {
  const clamp = (value: number) => Math.min(SCALE, Math.max(0, Math.round(value * SCALE)));
  if (frame.width <= 0 || frame.height <= 0) return [0, 0];
  return [clamp((x - frame.left) / frame.width), clamp((y - frame.top) / frame.height)];
}

/** One batch of a stroke, as it goes to the host. */
export interface Batch {
  stroke: number;
  width: number;
  end: boolean;
  points: number[];
}

/**
 * Cuts one pointer's stroke into batches of at most `DRAW_BATCH_MAX_POINTS` points. `add` keeps
 * points; `take` hands what waits as batches, the last one marked `end` when the stroke ended.
 * A point equal to the one before is dropped.
 */
export class StrokeBatcher {
  readonly stroke: number;
  private wireStroke: number;
  private count = 0;
  private completed: Batch[] = [];
  private waiting: number[] = [];
  private last: [number, number] | null = null;
  private ended = false;
  private sent = false;

  constructor(stroke: number) {
    this.stroke = stroke;
    this.wireStroke = stroke;
  }

  get nextStroke(): number {
    return (this.wireStroke % 4_294_967_295) + 1;
  }

  add(point: [number, number]): void {
    if (this.ended) return;
    if (this.last !== null && this.last[0] === point[0] && this.last[1] === point[1]) return;
    // Reserve one point to close a segment after a flush.
    if (this.count === 1_023 && this.last !== null) {
      this.ended = true;
      this.completed = this.take();
      this.ended = false;
      this.sent = false;
      this.wireStroke = this.nextStroke;
      this.waiting.push(...this.last);
      this.count = 1;
    }
    this.count += 1;
    this.last = point;
    this.waiting.push(point[0], point[1]);
  }

  end(): void {
    this.ended = true;
  }

  take(): Batch[] {
    const batches = this.completed;
    this.completed = [];
    while (this.waiting.length > 0) {
      const points = this.waiting.splice(0, 2 * DRAW_BATCH_MAX_POINTS);
      batches.push({ stroke: this.wireStroke, width: DRAW_WIDTH, end: false, points });
    }
    if (this.ended && !this.sent && batches.length === 0 && this.last !== null) {
      // The stroke ended with nothing new: its last point closes it.
      batches.push({ stroke: this.wireStroke, width: DRAW_WIDTH, end: true, points: [...this.last] });
    }
    const last = batches.at(-1);
    if (last !== undefined && this.ended) last.end = true;
    if (this.ended && batches.length > 0) this.sent = true;
    return batches;
  }
}

/** Pace even bursts of coalesced samples within the drawer's 40 batches per second. */
export class StrokeQueue {
  private pending: Batch[] = [];
  private timer: number | null = null;

  private readonly send: (batch: Batch) => void;

  constructor(send: (batch: Batch) => void) {
    this.send = send;
  }

  push(batches: Batch[]): void {
    for (const batch of batches) this.pending.push(batch);
    if (this.timer === null) this.flush();
  }

  private flush = (): void => {
    const batch = this.pending.shift();
    if (batch === undefined) {
      this.timer = null;
      return;
    }
    this.send(batch);
    this.timer = window.setTimeout(this.flush, 26);
  };

  clear(): void {
    if (this.timer !== null) window.clearTimeout(this.timer);
    this.timer = null;
    this.pending = [];
  }
}

/** How opaque a stroke is `age` milliseconds after its last point; 0 once it is gone. */
export function strokeAlpha(age: number): number {
  if (age <= DRAW_SHOWN_MS) return 1;
  if (age >= DRAW_SHOWN_MS + DRAW_FADE_MS) return 0;
  return 1 - (age - DRAW_SHOWN_MS) / DRAW_FADE_MS;
}

/** A stroke being shown: its points so far and when the last one came. */
export interface ShownStroke {
  color: number;
  width: number;
  points: number[];
  updated: number;
}

/** Adds one batch to the strokes shown, by its key. */
export function addBatch(
  shown: Map<string, ShownStroke>,
  key: string,
  batch: { color: number; width: number; points: readonly number[] },
  now: number,
): void {
  const stroke = shown.get(key) ?? { color: batch.color, width: batch.width, points: [], updated: now };
  stroke.color = batch.color;
  stroke.width = batch.width;
  stroke.updated = now;
  for (const value of batch.points) stroke.points.push(value);
  shown.set(key, stroke);
}

/** Forgets the strokes that faded out; whether any is still shown. */
export function pruneStrokes(shown: Map<string, ShownStroke>, now: number): boolean {
  for (const [key, stroke] of shown) {
    if (strokeAlpha(now - stroke.updated) === 0) shown.delete(key);
  }
  return shown.size > 0;
}

/** A stroke's key: its drawer's device and its number. */
export function strokeKey(drawer: { accountId: string; deviceId: string }, stroke: number): string {
  return `${drawer.accountId}:${drawer.deviceId}:${stroke}`;
}
