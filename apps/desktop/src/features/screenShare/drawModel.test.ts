import { describe, expect, it } from "vitest";

import { DRAW_BATCH_MAX_POINTS } from "../../bridge/screenShareBridge";

import {
  DRAW_ASK_AGAIN_MS,
  DRAW_FADE_MS,
  DRAW_SHOWN_MS,
  NO_DRAW,
  StrokeBatcher,
  addBatch,
  containRect,
  drawAnswered,
  drawAsked,
  drawButton,
  drawColor,
  framePoint,
  pruneStrokes,
  strokeAlpha,
  type ShownStroke,
} from "./drawModel";

describe("the viewer's Draw button", () => {
  it("asks once, says Asked until answered, and draws once allowed", () => {
    expect(drawButton(NO_DRAW, 0)).toEqual({ kind: "ask", disabled: false });
    const asked = drawAsked(NO_DRAW);
    expect(drawButton(asked, 0)).toEqual({ kind: "asked" });
    // Pressing again while asked changes nothing.
    expect(drawAsked(asked)).toBe(asked);
    const granted = drawAnswered(asked, "granted", 3, 1_000);
    expect(granted).toMatchObject({ status: "drawing", color: 3 });
    expect(drawButton(granted, 1_000)).toEqual({ kind: "drawing" });
  });

  it("rests after a no, an expiry or a revoke and remembers which for its notice", () => {
    for (const status of ["declined", "expired", "revoked"] as const) {
      const after = drawAnswered(drawAsked(NO_DRAW), status, 0, 5_000);
      expect(after).toMatchObject({ status: "idle", refused: status });
      expect(drawButton(after, 5_000)).toEqual({ kind: "ask", disabled: true });
      expect(drawButton(after, 5_000 + DRAW_ASK_AGAIN_MS)).toEqual({ kind: "ask", disabled: false });
    }
  });
});

describe("where a pointer lands on the shared frame", () => {
  it("follows the letterboxed picture and holds to its edges", () => {
    const frame = containRect({ left: 0, top: 0, width: 400, height: 400 }, 1_920, 1_080);
    expect(frame.width).toBe(400);
    expect(frame.height).toBeCloseTo(225);
    expect(frame.top).toBeCloseTo(87.5);
    expect(framePoint(0, frame.top, frame)).toEqual([0, 0]);
    expect(framePoint(400, frame.top + frame.height, frame)).toEqual([65_535, 65_535]);
    expect(framePoint(200, frame.top + frame.height / 2, frame)).toEqual([32_768, 32_768]);
    // Off the picture: held to the edge.
    expect(framePoint(-50, 0, frame)).toEqual([0, 0]);
  });
});

describe("a stroke's batches", () => {
  it("joins long strokes across flushes and wraps the id without using zero", () => {
    const batcher = new StrokeBatcher(4_294_967_295);
    for (let i = 0; i < 1_023; i += 1) batcher.add([i, i]);
    const first = batcher.take();
    for (let i = 1_023; i < 2_500; i += 1) batcher.add([i, i]);
    batcher.end();
    const batches = first.concat(batcher.take());
    expect(batches.filter((batch) => batch.end).map((batch) => batch.stroke)).toEqual([4_294_967_295, 1, 2]);
    for (const [stroke, start] of [[4_294_967_295, 0], [1, 1_022], [2, 2_044]] as const) {
      const points = batches.filter((batch) => batch.stroke === stroke).flatMap((batch) => batch.points);
      expect(points.length / 2).toBeLessThanOrEqual(1_024);
      expect(points[0]).toBe(start);
    }
    expect(batches.at(-1)?.points.at(-1)).toBe(2_499);
    expect(batcher.nextStroke).toBe(3);
  });

  it("cuts a long stroke into bounded batches and marks the last one", () => {
    const batcher = new StrokeBatcher(9);
    for (let index = 0; index < DRAW_BATCH_MAX_POINTS + 10; index += 1) batcher.add([index, index]);
    // A repeated point is dropped.
    batcher.add([DRAW_BATCH_MAX_POINTS + 9, DRAW_BATCH_MAX_POINTS + 9]);
    const first = batcher.take();
    expect(first.map((batch) => batch.points.length)).toEqual([2 * DRAW_BATCH_MAX_POINTS, 20]);
    expect(first.every((batch) => batch.stroke === 9 && !batch.end)).toBe(true);
    batcher.end();
    // Nothing new: the last point closes the stroke, once.
    expect(batcher.take()).toEqual([
      { stroke: 9, width: 4, end: true, points: [DRAW_BATCH_MAX_POINTS + 9, DRAW_BATCH_MAX_POINTS + 9] },
    ]);
    expect(batcher.take()).toEqual([]);
  });

  it("ends with the points still waiting", () => {
    const batcher = new StrokeBatcher(1);
    batcher.add([1, 2]);
    batcher.end();
    expect(batcher.take()).toEqual([{ stroke: 1, width: 4, end: true, points: [1, 2] }]);
  });
});

describe("a stroke's fade", () => {
  it("shows whole, fades, and is forgotten about three seconds after its last point", () => {
    expect(strokeAlpha(0)).toBe(1);
    expect(strokeAlpha(DRAW_SHOWN_MS)).toBe(1);
    expect(strokeAlpha(DRAW_SHOWN_MS + DRAW_FADE_MS / 2)).toBeCloseTo(0.5);
    expect(strokeAlpha(DRAW_SHOWN_MS + DRAW_FADE_MS)).toBe(0);
    const shown = new Map<string, ShownStroke>();
    addBatch(shown, "a", { color: 1, width: 4, points: [1, 1] }, 0);
    addBatch(shown, "b", { color: 2, width: 4, points: [2, 2] }, 1_000);
    // A new batch keeps its stroke alive.
    addBatch(shown, "a", { color: 1, width: 4, points: [3, 3] }, 2_000);
    expect(shown.get("a")?.points).toEqual([1, 1, 3, 3]);
    expect(pruneStrokes(shown, 1_000 + DRAW_SHOWN_MS + DRAW_FADE_MS)).toBe(true);
    expect([...shown.keys()]).toEqual(["a"]);
    expect(pruneStrokes(shown, 2_000 + DRAW_SHOWN_MS + DRAW_FADE_MS)).toBe(false);
  });

  it("gives an unknown colour index the first colour", () => {
    expect(drawColor(99)).toBe(drawColor(0));
  });
});
