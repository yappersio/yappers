// The one deterministic link-map layout every experience's LinkMap style
// shares (design-system 2.7). A style may reshape edges (metro right angles,
// arcs, pixel wires) but never moves nodes.
//
// - Up to 8 other nodes: a ring of radius 0.36 of the box's shorter side,
//   the first node at 12 o'clock, clockwise in list order. The self node sits
//   at the centre (Home, Devices) or takes the ring's first place (voice,
//   where everyone in the call stands on the ring).
// - Above 8: a two-column grid of rows under the self node, at most 25 nodes
//   in all (the voice-stage maximum); the rest become one "+N" node.

import type { LinkNode } from "./decorSlots";

export const LINK_MAP_RING_MAX = 8;
export const LINK_MAP_MAX_NODES = 25;
const RING_RADIUS = 0.36;
/** Grid rows never spread wider apart than this. */
const GRID_ROW_PITCH_MAX = 36;

export type LinkMapSelf = "centre" | "ring";

export type PlacedLinkNode =
  | { kind: "node"; id: string; node: LinkNode; x: number; y: number }
  | { kind: "more"; id: "more"; count: number; x: number; y: number };

export interface LinkMapLayout {
  mode: "ring" | "grid";
  nodes: PlacedLinkNode[];
}

function round(value: number): number {
  return Math.round(value * 100) / 100;
}

export function layoutLinkMap(
  nodes: LinkNode[],
  box: { w: number; h: number },
  self: LinkMapSelf = "centre",
): LinkMapLayout {
  const selfNode = nodes.find((node) => node.kind === "self") ?? null;
  const others = nodes.filter((node) => node !== selfNode);
  const cx = box.w / 2;
  const cy = box.h / 2;

  if (others.length <= LINK_MAP_RING_MAX) {
    const radius = RING_RADIUS * Math.min(box.w, box.h);
    const ring = self === "ring" && selfNode !== null ? [selfNode, ...others] : others;
    const placed: PlacedLinkNode[] = ring.map((node, index) => {
      const angle = (index / ring.length) * 2 * Math.PI;
      return {
        kind: "node",
        id: node.id,
        node,
        x: round(cx + radius * Math.sin(angle)),
        y: round(cy - radius * Math.cos(angle)),
      };
    });
    if (self === "centre" && selfNode !== null) {
      placed.unshift({ kind: "node", id: selfNode.id, node: selfNode, x: round(cx), y: round(cy) });
    }
    return { mode: "ring", nodes: placed };
  }

  const capacity = LINK_MAP_MAX_NODES - (selfNode === null ? 0 : 1);
  const overflow = others.length > capacity;
  const shown = overflow ? others.slice(0, capacity - 1) : others;
  const cells = shown.length + (overflow ? 1 : 0);
  // Row slots from the top: the self node's row (if any), then the grid rows.
  const leading = selfNode === null ? 0 : 1;
  const slots = Math.ceil(cells / 2) + leading;
  const pitch = Math.min(GRID_ROW_PITCH_MAX, box.h / (slots + 1));
  const cellX = (index: number) => round(index % 2 === 0 ? box.w / 4 : (box.w * 3) / 4);
  const cellY = (index: number) => round(pitch * (Math.floor(index / 2) + leading + 1));

  const placed: PlacedLinkNode[] = [];
  if (selfNode !== null) {
    placed.push({ kind: "node", id: selfNode.id, node: selfNode, x: round(cx), y: round(pitch) });
  }
  shown.forEach((node, index) => {
    placed.push({ kind: "node", id: node.id, node, x: cellX(index), y: cellY(index) });
  });
  if (overflow) {
    placed.push({
      kind: "more",
      id: "more",
      count: others.length - shown.length,
      x: cellX(shown.length),
      y: cellY(shown.length),
    });
  }
  return { mode: "grid", nodes: placed };
}
