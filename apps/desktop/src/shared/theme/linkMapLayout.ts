// The one deterministic link-map layout every experience's LinkMap style
// shares (design-system 2.7). A style may reshape edges (metro right angles,
// arcs, pixel wires) but never moves nodes.
//
// - Up to 8 other nodes: a ring of radius 0.36 of the field's shorter side,
//   the first node at 12 o'clock, clockwise in list order. The self node sits
//   at the centre (Home, Devices) or takes the ring's first place (voice,
//   where everyone in the call stands on the ring).
// - Above 8: a two-column grid of rows under the self node, at most 25 nodes
//   in all (the voice-stage maximum); the rest become one "+N" node.
// - Never more than the field holds: a node is a block (the node and its
//   label, at the widest label the style draws), and a ring or a grid whose
//   blocks would overlap is not used. A field that fits fewer than 8 keeps
//   the ring and gives its last place to the "+N" node; a grid that holds
//   fewer than twice what the ring does is not worth its crowded lines, and
//   the ring keeps its place.
// - When some nodes do not fit, the ones drawn are those with a live link
//   first (speaking, then the first relayed one, so a relay is never hidden
//   behind a crowd of direct ones, then direct, relayed, opening), then the
//   rest, each group in list order; the drawn ones keep their list order, so
//   a link coming and going never moves a node that stays within the cap.

import type { LinkNode } from "./decorSlots";

export const LINK_MAP_RING_MAX = 8;
export const LINK_MAP_MAX_NODES = 25;
const RING_RADIUS = 0.36;
/** Grid rows never spread wider apart than this. */
const GRID_ROW_PITCH_MAX = 36;
/** Air between two blocks. */
const BLOCK_GAP = 1;
/** A grid replaces a full ring only when it holds this many times as many nodes. */
const GRID_GAIN = 2;

export type LinkMapSelf = "centre" | "ring";

/**
 * How a style spends the layout:
 * - `box`: the drawing; `field`: the part of it nodes are placed in (the whole box unless the
 *   style keeps a band clear, like Relay's state row and legend);
 * - `nodeR`, `selfR`: the radius of a node and of the self node;
 * - `labelGap`, `labelH`: the gap from a node's edge to its label, and the label's height;
 * - `labelChars`, `selfChars`: the most columns a label takes (`truncateLinkLabel`), and the
 *   self node's (a style that draws its own word for you keeps it short); `charW`: a column's
 *   width;
 * - `more`: where the "+N" text stands when the style keeps it out of the ring, in a corner
 *   (Relay); otherwise the ring gives it a place.
 */
export interface LinkMapFrame {
  box: { w: number; h: number };
  field?: { x: number; y: number; w: number; h: number };
  more?: { x: number; y: number };
  nodeR: number;
  selfR: number;
  labelGap: number;
  labelH: number;
  labelChars: number;
  selfChars: number;
  charW: number;
}

/** What a node takes up around its centre: the widest label, and the extents above and below. */
export interface LinkMapBlock {
  w: number;
  up: number;
  down: number;
}

export function blockOf(frame: LinkMapFrame, self = false): LinkMapBlock {
  const radius = self ? frame.selfR : frame.nodeR;
  const chars = self ? frame.selfChars : frame.labelChars;
  return {
    w: Math.max(2 * radius, chars * frame.charW),
    up: radius,
    down: radius + frame.labelGap + frame.labelH,
  };
}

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

interface Point {
  x: number;
  y: number;
}

function overlaps(a: Point, aBlock: LinkMapBlock, b: Point, bBlock: LinkMapBlock): boolean {
  return (
    Math.abs(a.x - b.x) < (aBlock.w + bBlock.w) / 2 + BLOCK_GAP &&
    a.y - aBlock.up < b.y + bBlock.down + BLOCK_GAP &&
    b.y - bBlock.up < a.y + aBlock.down + BLOCK_GAP
  );
}

/** How soon a node is drawn when the field is full (see the header); lower first. */
function drawRank(node: LinkNode, firstRelayed: boolean): number {
  if (node.speaking === true) return -2;
  if (firstRelayed) return -1;
  switch (node.path) {
    case "direct":
      return 0;
    case "relayed":
      return 1;
    case "connecting":
      return 2;
    default:
      return 3;
  }
}

/** The `count` nodes drawn first (see the header), in list order. */
function drawnFirst(others: readonly LinkNode[], count: number): LinkNode[] {
  const relayedAt = others.findIndex((node) => node.path === "relayed");
  return others
    .map((node, index) => ({ node, index, rank: drawRank(node, index === relayedAt) }))
    .sort((a, b) => a.rank - b.rank || a.index - b.index)
    .slice(0, count)
    .sort((a, b) => a.index - b.index)
    .map((entry) => entry.node);
}

export function layoutLinkMap(
  nodes: LinkNode[],
  frame: LinkMapFrame,
  self: LinkMapSelf = "centre",
): LinkMapLayout {
  const selfNode = nodes.find((node) => node.kind === "self") ?? null;
  const others = nodes.filter((node) => node !== selfNode);
  const field = frame.field ?? { x: 0, y: 0, ...frame.box };
  const cx = field.x + field.w / 2;
  const cy = field.y + field.h / 2;
  const block = blockOf(frame);
  const selfBlock = blockOf(frame, true);
  const onRing = self === "ring" && selfNode !== null;
  const leading = selfNode === null ? 0 : 1;

  // Ring: the places of a ring of `places`, and whether their blocks keep clear of each other
  // (and of the self node at the centre).
  const radius = RING_RADIUS * Math.min(field.w, field.h);
  const ringAt = (index: number, places: number): Point => {
    const angle = (index / places) * 2 * Math.PI;
    return { x: round(cx + radius * Math.sin(angle)), y: round(cy - radius * Math.cos(angle)) };
  };
  // The self node's block is its own where it stands: on the ring (voice) as its first place.
  const blockAt = (index: number) => (onRing && index === 0 ? selfBlock : block);
  const ringFits = (places: number): boolean => {
    const points = Array.from({ length: places }, (_unused, index) => ringAt(index, places));
    const centre = { x: round(cx), y: round(cy) };
    for (let a = 0; a < places; a += 1) {
      if (!onRing && selfNode !== null && overlaps(points[a], block, centre, selfBlock)) {
        return false;
      }
      for (let b = a + 1; b < places; b += 1) {
        if (overlaps(points[a], blockAt(a), points[b], blockAt(b))) return false;
      }
    }
    return true;
  };
  // The most places every smaller ring also fits, so a ring never fits at 8 and not at 5.
  const mostPlaces = LINK_MAP_RING_MAX + (onRing ? 1 : 0);
  let places = 1;
  while (places < mostPlaces && ringFits(places + 1)) places += 1;
  const ringSlots = places - (onRing ? 1 : 0);

  // Grid: rows that keep a block's height apart, two columns that hold a block each.
  const rowPitch = block.up + block.down + BLOCK_GAP;
  const gridRows =
    block.w * 2 + BLOCK_GAP > field.w ? 0 : Math.floor(field.h / rowPitch) - 1 - leading;
  // A centre map keeps its self node central even in a crowd. Leave the
  // rows whose blocks would touch it empty; voice/ring keeps its old rows.
  const centreRows: number[] = [];
  if (self === "centre" && selfNode !== null && block.w * 2 + BLOCK_GAP <= field.w) {
    const rows = Math.max(0, Math.floor((field.h - block.up - block.down) / rowPitch) + 1);
    const occupiedH = rows > 0 ? (rows - 1) * rowPitch + block.up + block.down : 0;
    const top = field.y + (field.h - occupiedH) / 2 + block.up;
    for (let row = 0; row < rows; row += 1) {
      const y = round(top + row * rowPitch);
      if (![field.x + field.w / 4, field.x + field.w * 3 / 4].some((x) =>
        overlaps({ x, y }, block, { x: cx, y: cy }, selfBlock))) centreRows.push(y);
    }
  }
  const centredGrid = self === "centre" && selfNode !== null;
  const gridCapacity = Math.max(0, Math.min(LINK_MAP_MAX_NODES - leading,
    centredGrid ? Math.min(centreRows.length * 2, gridRows * 2) : gridRows * 2));

  if (others.length <= ringSlots || gridCapacity < ringSlots * GRID_GAIN) {
    const overflow = others.length > ringSlots;
    const inRing = overflow && frame.more === undefined;
    const shown = overflow ? drawnFirst(others, Math.max(0, ringSlots - (inRing ? 1 : 0))) : others;
    const ring = onRing ? [selfNode, ...shown] : shown;
    const total = ring.length + (inRing ? 1 : 0);
    const placed: PlacedLinkNode[] = ring.map((node, index) => ({
      kind: "node",
      id: node.id,
      node,
      ...ringAt(index, total),
    }));
    if (overflow) {
      const count = others.length - shown.length;
      const at = frame.more ?? ringAt(ring.length, total);
      placed.push({ kind: "more", id: "more", count, ...at });
    }
    if (!onRing && selfNode !== null) {
      placed.unshift({ kind: "node", id: selfNode.id, node: selfNode, x: round(cx), y: round(cy) });
    }
    return { mode: "ring", nodes: placed };
  }

  const overflow = others.length > gridCapacity;
  const shown = overflow ? drawnFirst(others, gridCapacity - 1) : others;
  const cells = shown.length + (overflow ? 1 : 0);
  // Row slots from the top: the self node's row (if any), then the grid rows.
  const slots = Math.ceil(cells / 2) + leading;
  const pitch = Math.min(GRID_ROW_PITCH_MAX, field.h / (slots + 1));
  const centreRowCount = Math.ceil(cells / 2);
  const usedCentreRows = centredGrid ? Array.from({ length: centreRowCount }, (_, index) => {
    const position = centreRowCount === 1 ? Math.floor((centreRows.length - 1) / 2) :
      Math.round(index * (centreRows.length - 1) / (centreRowCount - 1));
    return centreRows[position];
  }) : [];
  const cellX = (index: number) =>
    round(field.x + (index % 2 === 0 ? field.w / 4 : (field.w * 3) / 4));
  const cellY = (index: number) => centredGrid ? usedCentreRows[Math.floor(index / 2)] :
    round(field.y + pitch * (Math.floor(index / 2) + leading + 1));

  const placed: PlacedLinkNode[] = [];
  if (selfNode !== null) {
    const at = { x: round(cx), y: round(centredGrid ? cy : field.y + pitch) };
    placed.push({ kind: "node", id: selfNode.id, node: selfNode, ...at });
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
