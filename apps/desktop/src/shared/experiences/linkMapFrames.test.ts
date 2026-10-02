// The crowd checks of every look's link map: however many people are on the
// map, the blocks the shared layout places (a node with its widest label)
// never overlap one another, the "+N" text, or a band the style keeps clear;
// stay inside the drawing; and every node the map does not draw is counted in
// its "+N". Night Transit lays its people on lines instead (`planLanes`,
// tested in night/decor/linkMap.test.ts).

import { describe, expect, it } from "vitest";

import { LINK_MAP_FRAME as DEFAULT_FRAME } from "../../app/shell/decor-defaults/LinkMap";
import type { LinkNode } from "../theme/decorSlots";
import { blockOf, layoutLinkMap, type LinkMapFrame, type PlacedLinkNode } from "../theme/linkMapLayout";
import { labelColumns, linkLabel } from "../theme/linkMapModel";
import { LINK_MAP_FRAME as HORIZON_FRAME } from "./horizon/decor/LinkMap";
import { LINK_MAP_FRAME as LENS_FRAME } from "./lens/decor/LinkMap";
import { LINK_MAP_FRAME as PIXEL_FRAME } from "./pixel/decor/LinkMap";
import { LINK_MAP_FRAME as RELAY_FRAME } from "./relay/decor/LinkMap";
import { LINK_MAP_FRAME as SKY_FRAME } from "./sky/decor/LinkMap";
import { LINK_MAP_FRAME as NIGHT_FRAME } from "./night/decor/LinkMap";

const FRAMES: Record<string, LinkMapFrame> = {
  default: DEFAULT_FRAME,
  sky: SKY_FRAME,
  lens: LENS_FRAME,
  horizon: HORIZON_FRAME,
  pixel: PIXEL_FRAME,
  relay: RELAY_FRAME,
  night: NIGHT_FRAME,
};

/** Relay's state row (to y 19.5) and its legend (from y 139.5): nothing else stands there. */
const RELAY_BANDS = [
  { t: 0, b: 19.5 },
  { t: 139.5, b: 156 },
] as const;

const SELF: LinkNode = { id: "me", kind: "self", label: "You" };
const CROWDS = [0, 1, 3, 6, 7, 8, 9, 12, 20, 34, 50, 60];

/** People with the longest names a label cuts: a hex id, a long given name, wide characters. */
function crowd(count: number): LinkNode[] {
  const names = ["0e1eedbf0d1e", "Maximilian-Alexander", "Featherstonehaugh", "\u6771\u4eac\u592a\u90ce", "WWWWWWWWWW", "Al"];
  return Array.from({ length: count }, (_unused, index): LinkNode => ({
    id: `p${index}`,
    kind: index % 9 === 8 ? "device" : "peer",
    label: names[index % names.length],
    ...(index % 3 === 0 ? { path: "direct" as const } : index % 3 === 1 ? { path: "relayed" as const } : {}),
  }));
}

interface Rect {
  id: string;
  l: number;
  r: number;
  t: number;
  b: number;
}

/** A placed block's rectangle, with the label cut as the style cuts it (never wider than its columns). */
function rectOf(placed: PlacedLinkNode, frame: LinkMapFrame): Rect {
  if (placed.kind === "more") {
    // The "+N" text: on the ring a node's block, in a style's corner right-aligned text of 8 columns.
    if (frame.more !== undefined) {
      const w = 8 * frame.charW;
      return { id: placed.id, l: placed.x - w, r: placed.x, t: placed.y - frame.labelH, b: placed.y };
    }
    const block = blockOf(frame);
    return { id: placed.id, l: placed.x - block.w / 2, r: placed.x + block.w / 2, t: placed.y - block.up, b: placed.y + block.down };
  }
  const self = placed.node.kind === "self";
  const block = blockOf(frame, self);
  const columns = self ? frame.selfChars : frame.labelChars;
  expect(labelColumns(linkLabel(placed.node, columns))).toBeLessThanOrEqual(columns);
  return { id: placed.id, l: placed.x - block.w / 2, r: placed.x + block.w / 2, t: placed.y - block.up, b: placed.y + block.down };
}

describe.each(Object.entries(FRAMES))("the %s link map in a crowd", (_name, frame) => {
  for (const self of ["centre", "ring"] as const) {
    it(`keeps every block apart and inside the drawing, with ${self} layout`, () => {
      for (const count of CROWDS) {
        const layout = layoutLinkMap([SELF, ...crowd(count)], frame, self);
        if (self === "centre") {
          const field = frame.field ?? { x: 0, y: 0, w: frame.box.w, h: frame.box.h };
          expect(layout.nodes.find((node) => node.id === SELF.id)).toMatchObject({ x: field.x + field.w / 2, y: field.y + field.h / 2 });
        }
        const rects = layout.nodes.map((node) => rectOf(node, frame));
        for (let a = 0; a < rects.length; a += 1) {
          const p = rects[a];
          expect(p.l, `${count} people: ${p.id} left`).toBeGreaterThanOrEqual(0);
          expect(p.r, `${count} people: ${p.id} right`).toBeLessThanOrEqual(frame.box.w);
          expect(p.t, `${count} people: ${p.id} top`).toBeGreaterThanOrEqual(0);
          expect(p.b, `${count} people: ${p.id} bottom`).toBeLessThanOrEqual(frame.box.h);
          for (let b = a + 1; b < rects.length; b += 1) {
            const q = rects[b];
            const clash = p.l < q.r && q.l < p.r && p.t < q.b && q.t < p.b;
            expect(clash, `${count} people: ${p.id} and ${q.id} overlap`).toBe(false);
          }
        }
      }
    });
  }

  it("counts every person it does not draw in its +N", () => {
    for (const count of CROWDS) {
      const layout = layoutLinkMap([SELF, ...crowd(count)], frame);
      const drawn = layout.nodes.filter((node) => node.kind === "node" && node.node.kind !== "self").length;
      const more = layout.nodes.find((node) => node.kind === "more");
      expect(drawn + (more?.kind === "more" ? more.count : 0)).toBe(count);
      // A crowd that fits shows no +N.
      if (more === undefined) expect(drawn).toBe(count);
    }
  });

  it("draws at least five people before it counts the rest", () => {
    const layout = layoutLinkMap([SELF, ...crowd(50)], frame);
    const drawn = layout.nodes.filter((node) => node.kind === "node" && node.node.kind !== "self").length;
    expect(drawn).toBeGreaterThanOrEqual(5);
  });
});

describe("Relay's link map keeps its bands clear", () => {
  it("stands nobody in the state row or on the legend, and the +N in the corner between them", () => {
    for (const count of CROWDS) {
      const layout = layoutLinkMap([SELF, ...crowd(count)], RELAY_FRAME);
      for (const node of layout.nodes) {
        const rect = rectOf(node, RELAY_FRAME);
        for (const band of RELAY_BANDS) {
          expect(rect.b <= band.t || rect.t >= band.b, `${count} people: ${node.id} in a band`).toBe(true);
        }
      }
    }
  });
});
