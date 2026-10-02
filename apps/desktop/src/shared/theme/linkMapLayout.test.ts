import { describe, expect, it } from "vitest";

import type { LinkNode } from "./decorSlots";
import {
  LINK_MAP_MAX_NODES,
  blockOf,
  layoutLinkMap,
  type LinkMapFrame,
  type PlacedLinkNode,
} from "./linkMapLayout";

const self: LinkNode = { id: "me", kind: "self", label: "You" };
const peers = (count: number): LinkNode[] =>
  Array.from({ length: count }, (_unused, index) => ({ id: `p${index}`, kind: "peer", label: `Peer ${index}` }));

/** A style with small blocks (a 30 px label under a 16 px node), so only the box limits the layout. */
const frameOf = (box: { w: number; h: number }, extra: Partial<LinkMapFrame> = {}): LinkMapFrame => ({
  box,
  nodeR: 8,
  selfR: 11,
  labelGap: 4,
  labelH: 10,
  labelChars: 6,
  selfChars: 4,
  charW: 5,
  ...extra,
});

const BOX = frameOf({ w: 280, h: 240 });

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

  it("keeps up to 8 others on the ring and switches to a two-column grid above, where the box holds one", () => {
    const tall = frameOf({ w: 280, h: 440 });
    expect(layoutLinkMap([self, ...peers(8)], tall).mode).toBe("ring");
    const grid = layoutLinkMap([self, ...peers(9)], tall);
    expect(grid.mode).toBe("grid");
    const columns = new Set(grid.nodes.slice(1).map((node) => node.x));
    expect([...columns].sort((a, b) => a - b)).toEqual([70, 210]);
    expect(grid.nodes[0]).toMatchObject({ id: "me", x: 140, y: 220 });
    expect(grid.nodes.slice(1).some((node) => node.y < 220)).toBe(true);
    expect(grid.nodes.slice(1).some((node) => node.y > 220)).toBe(true);
  });

  it("keeps the ring where a grid would hold less than twice as many", () => {
    // 280 x 240 holds ten in a grid, eight on a ring.
    const layout = layoutLinkMap([self, ...peers(9)], BOX);
    expect(layout.mode).toBe("ring");
    expect(layout.nodes[layout.nodes.length - 1]).toMatchObject({ kind: "more", count: 2 });
  });

  it("shows at most 25 nodes and folds the rest into a +N node", () => {
    const layout = layoutLinkMap([self, ...peers(40)], frameOf({ w: 280, h: 640 }));
    expect(layout.nodes).toHaveLength(LINK_MAP_MAX_NODES);
    const more = layout.nodes[layout.nodes.length - 1];
    expect(more).toMatchObject({ kind: "more", count: 40 - 23 });
  });

  it("fits every node inside the box, even a short one", () => {
    for (const count of [0, 1, 5, 8, 9, 24, 60]) {
      for (const box of [{ w: 264, h: 200 }, { w: 290, h: 900 }]) {
        for (const node of layoutLinkMap([self, ...peers(count)], frameOf(box)).nodes) {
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

/** The rectangle a placed node's block takes (its widest label included). */
function blockRect(placed: PlacedLinkNode, frame: LinkMapFrame) {
  const isSelf = placed.kind === "node" && placed.node.kind === "self";
  const block = blockOf(frame, isSelf);
  return { l: placed.x - block.w / 2, r: placed.x + block.w / 2, t: placed.y - block.up, b: placed.y + block.down };
}

function overlapping(nodes: readonly PlacedLinkNode[], frame: LinkMapFrame): string[] {
  const rects = nodes.map((node) => ({ id: node.id, ...blockRect(node, frame) }));
  const clashes: string[] = [];
  for (let a = 0; a < rects.length; a += 1) {
    for (let b = a + 1; b < rects.length; b += 1) {
      const p = rects[a];
      const q = rects[b];
      if (p.l < q.r && q.l < p.r && p.t < q.b && q.t < p.b) clashes.push(`${p.id}/${q.id}`);
    }
  }
  return clashes;
}

describe("layoutLinkMap in a crowd", () => {
  // Wide labels in a small field: eight blocks on the ring would overlap.
  const TIGHT = frameOf({ w: 238, h: 124 }, { labelChars: 9, charW: 5.5 });

  it("never overlaps two blocks, whatever the crowd, in a small field", () => {
    for (const self_ of ["centre", "ring"] as const) {
      for (const count of [0, 1, 3, 5, 7, 8, 9, 12, 20, 50, 60]) {
        const layout = layoutLinkMap([self, ...peers(count)], TIGHT, self_);
        expect(overlapping(layout.nodes, TIGHT)).toEqual([]);
      }
    }
  });

  it("gives the last place of a ring that fits fewer than eight to the +N node", () => {
    const layout = layoutLinkMap([self, ...peers(20)], TIGHT);
    expect(layout.mode).toBe("ring");
    const more = layout.nodes[layout.nodes.length - 1];
    if (more.kind !== "more") throw new Error("the last place is not the +N node");
    const drawn = layout.nodes.filter((node) => node.kind === "node" && node.node.kind !== "self");
    expect(drawn.length).toBeLessThan(8);
    expect(drawn.length + more.count).toBe(20);
  });

  it("counts every node it does not draw", () => {
    for (const count of [9, 20, 50]) {
      const layout = layoutLinkMap([self, ...peers(count)], TIGHT);
      const more = layout.nodes.find((node) => node.kind === "more");
      const drawn = layout.nodes.filter((node) => node.kind === "node" && node.node.kind !== "self").length;
      expect(more?.kind === "more" ? drawn + more.count : null).toBe(count);
    }
  });

  it("draws the nodes with a live link first, and keeps them in list order", () => {
    const crowd = peers(20).map((node, index): LinkNode => {
      if (index === 15) return { ...node, path: "relayed" };
      if (index === 17) return { ...node, path: "direct" };
      return node;
    });
    const layout = layoutLinkMap([self, ...crowd], TIGHT);
    const drawn = layout.nodes.flatMap((node) => (node.kind === "node" && node.node.kind !== "self" ? [node.id] : []));
    expect(drawn).toContain("p15");
    expect(drawn).toContain("p17");
    // The unlinked ones drawn are the first in the list, and nobody is reordered.
    expect(drawn).toEqual([...drawn].sort((a, b) => Number(a.slice(1)) - Number(b.slice(1))));
    expect(drawn.slice(0, drawn.length - 2)).toEqual(
      Array.from({ length: drawn.length - 2 }, (_unused, index) => `p${index}`),
    );
  });

  it("draws a speaking node before a linked one", () => {
    const crowd = peers(20).map((node, index): LinkNode => {
      if (index === 18) return { ...node, speaking: true };
      if (index === 3) return { ...node, path: "direct" };
      return node;
    });
    const layout = layoutLinkMap([self, ...crowd], frameOf({ w: 238, h: 124 }, { labelChars: 9, charW: 5.5 }));
    const drawn = layout.nodes.flatMap((node) => (node.kind === "node" ? [node.id] : []));
    expect(drawn).toContain("p18");
  });

  it("never hides the only relayed node behind a crowd of direct ones", () => {
    const crowd = peers(20).map((node, index): LinkNode => ({
      ...node,
      path: index === 19 ? "relayed" : "direct",
    }));
    const layout = layoutLinkMap([self, ...crowd], TIGHT);
    const drawn = layout.nodes.flatMap((node) => (node.kind === "node" ? [node.id] : []));
    expect(drawn).toContain("p19");
    expect(drawn.filter((id) => id !== "me" && id !== "p19").every((id) => Number(id.slice(1)) < 19)).toBe(true);
  });

  it("puts the +N text where the style keeps it, and gives the ring's places to nodes", () => {
    const corner = { x: 226, y: 126 };
    const cornered = frameOf({ w: 238, h: 124 }, { labelChars: 6, charW: 5.5, more: corner });
    const ringed = frameOf({ w: 238, h: 124 }, { labelChars: 6, charW: 5.5 });
    const inCorner = layoutLinkMap([self, ...peers(20)], cornered);
    const inRing = layoutLinkMap([self, ...peers(20)], ringed);
    const more = inCorner.nodes[inCorner.nodes.length - 1];
    expect(more).toMatchObject({ kind: "more", x: 226, y: 126 });
    const drawn = (layout: typeof inCorner) => layout.nodes.filter((node) => node.kind === "node" && node.node.kind !== "self").length;
    expect(drawn(inCorner)).toBe(drawn(inRing) + 1);
    if (more.kind === "more") expect(drawn(inCorner) + more.count).toBe(20);
    // Nothing overflows, nothing is put in the corner.
    expect(layoutLinkMap([self, ...peers(3)], cornered).nodes.some((node) => node.kind === "more")).toBe(false);
  });

  it("keeps a node where it is while its link comes and goes, as long as everyone is drawn", () => {
    const at = (path: LinkNode["path"]) =>
      layoutLinkMap([self, ...peers(5).map((node, index): LinkNode => (index === 2 ? { ...node, path } : node))], TIGHT);
    const positions = (layout: ReturnType<typeof at>) => layout.nodes.map((node) => [node.id, node.x, node.y]);
    expect(positions(at("direct"))).toEqual(positions(at(undefined)));
    expect(positions(at("relayed"))).toEqual(positions(at("connecting")));
  });
});
