import { describe, expect, it } from "vitest";

import type { LinkNode } from "./decorSlots";
import { LINK_MAP_MAX_NODES, layoutLinkMap } from "./linkMapLayout";

const self: LinkNode = { id: "me", kind: "self", label: "You" };
const peers = (count: number): LinkNode[] =>
  Array.from({ length: count }, (_, index) => ({ id: `p${index}`, kind: "peer", label: `Peer ${index}` }));

const BOX = { w: 280, h: 240 };

describe("layoutLinkMap", () => {
  it("puts self at the centre and the first other node at 12 o'clock", () => {
    const layout = layoutLinkMap([self, ...peers(4)], BOX);
    expect(layout.mode).toBe("ring");
    expect(layout.nodes[0]).toMatchObject({ id: "me", x: 140, y: 120 });
    expect(layout.nodes[1]).toMatchObject({ id: "p0", x: 140 });
    expect(layout.nodes[1].y).toBeCloseTo(120 - 0.36 * 240, 1);
  });

  it("goes clockwise in list order on a ring of 0.36 of the shorter side", () => {
    const layout = layoutLinkMap([self, ...peers(4)], BOX);
    const [, top, right, bottom, left] = layout.nodes;
    expect(right.x).toBeGreaterThan(140);
    expect(bottom.y).toBeGreaterThan(120);
    expect(left.x).toBeLessThan(140);
    for (const node of [top, right, bottom, left]) {
      expect(Math.hypot(node.x - 140, node.y - 120)).toBeCloseTo(0.36 * 240, 1);
    }
  });

  it("puts self first on the ring for voice", () => {
    const layout = layoutLinkMap([self, ...peers(2)], BOX, "ring");
    expect(layout.nodes.map((node) => node.id)).toEqual(["me", "p0", "p1"]);
    expect(layout.nodes[0].x).toBe(140);
    expect(layout.nodes[0].y).toBeCloseTo(120 - 0.36 * 240, 1);
  });

  it("keeps up to 8 others on the ring and switches to a two-column grid above", () => {
    expect(layoutLinkMap([self, ...peers(8)], BOX).mode).toBe("ring");
    const grid = layoutLinkMap([self, ...peers(9)], BOX);
    expect(grid.mode).toBe("grid");
    const columns = new Set(grid.nodes.slice(1).map((node) => node.x));
    expect([...columns].sort((a, b) => a - b)).toEqual([70, 210]);
    expect(grid.nodes[0]).toMatchObject({ id: "me", x: 140 });
    expect(grid.nodes.slice(1).every((node) => node.y > grid.nodes[0].y)).toBe(true);
  });

  it("shows at most 25 nodes and folds the rest into a +N node", () => {
    const layout = layoutLinkMap([self, ...peers(40)], { w: 280, h: 640 });
    expect(layout.nodes).toHaveLength(LINK_MAP_MAX_NODES);
    const more = layout.nodes[layout.nodes.length - 1];
    expect(more).toMatchObject({ kind: "more", count: 40 - 23 });
  });

  it("fits every node inside the box, even a short one", () => {
    for (const count of [0, 1, 5, 8, 9, 24, 60]) {
      for (const box of [{ w: 264, h: 200 }, { w: 290, h: 900 }]) {
        for (const node of layoutLinkMap([self, ...peers(count)], box).nodes) {
          expect(node.x).toBeGreaterThanOrEqual(0);
          expect(node.x).toBeLessThanOrEqual(box.w);
          expect(node.y).toBeGreaterThanOrEqual(0);
          expect(node.y).toBeLessThanOrEqual(box.h);
        }
      }
    }
  });

  it("is deterministic", () => {
    const nodes = [self, ...peers(12)];
    expect(layoutLinkMap(nodes, BOX)).toEqual(layoutLinkMap(nodes, BOX));
  });
});
