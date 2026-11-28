/**
 * Relay's cut-corner frame geometry: one stroked path at the element's edge,
 * inset by half the line so the stroke fits inside the clipped panel. The
 * corners keep the caller's `--hub-cut-tl/tr/br/bl` lengths; a side that a
 * neighbouring Canvas pane shares is left to the gap's separator line.
 */

export type CutSide = "top" | "right" | "bottom" | "left";

export interface CutCorners {
  tl: number;
  tr: number;
  br: number;
  bl: number;
}

interface Point {
  x: number;
  y: number;
}

interface Segment {
  start: Point;
  end: Point;
  drawn: boolean;
}

const DIAGONAL_INSET = Math.SQRT2 - 1;

/**
 * The `d` of the ring for a `width` x `height` box: edges and 45° corner cuts
 * inset by `lineWidth / 2`, with shared sides omitted. A closed ring is one
 * `Z` path; omitted sides leave open subpaths so no line runs along a seam.
 */
export function cutCornerRingPath(
  width: number,
  height: number,
  corners: CutCorners,
  lineWidth: number,
  hidden: readonly CutSide[] = [],
): string {
  const w = Math.max(0, width);
  const h = Math.max(0, height);
  const d = Math.max(0, lineWidth) / 2;
  const k = d * DIAGONAL_INSET;
  const half = Math.min(w, h) / 2;
  const tl = clampCut(corners.tl, half);
  const tr = clampCut(corners.tr, half);
  const br = clampCut(corners.br, half);
  const bl = clampCut(corners.bl, half);

  // Each corner has two inset points; a square corner has one.
  const tlTop = tl > 0 ? { x: tl + k, y: d } : { x: d, y: d };
  const tlSide = tl > 0 ? { x: d, y: tl + k } : tlTop;
  const trTop = tr > 0 ? { x: w - tr - k, y: d } : { x: w - d, y: d };
  const trSide = tr > 0 ? { x: w - d, y: tr + k } : trTop;
  const brSide = br > 0 ? { x: w - d, y: h - br - k } : { x: w - d, y: h - d };
  const brBottom = br > 0 ? { x: w - br - k, y: h - d } : brSide;
  const blBottom = bl > 0 ? { x: bl + k, y: h - d } : { x: d, y: h - d };
  const blSide = bl > 0 ? { x: d, y: h - bl - k } : blBottom;

  const hiddenSet = new Set(hidden);
  const edges: Segment[] = [
    { start: tlTop, end: trTop, drawn: !hiddenSet.has("top") },
    { start: trTop, end: trSide, drawn: !hiddenSet.has("top") || !hiddenSet.has("right") },
    { start: trSide, end: brSide, drawn: !hiddenSet.has("right") },
    { start: brSide, end: brBottom, drawn: !hiddenSet.has("right") || !hiddenSet.has("bottom") },
    { start: brBottom, end: blBottom, drawn: !hiddenSet.has("bottom") },
    { start: blBottom, end: blSide, drawn: !hiddenSet.has("bottom") || !hiddenSet.has("left") },
    { start: blSide, end: tlSide, drawn: !hiddenSet.has("left") },
    { start: tlSide, end: tlTop, drawn: !hiddenSet.has("left") || !hiddenSet.has("top") },
  ].filter((edge) => !samePoint(edge.start, edge.end));

  let path = "";
  let open = false;
  let last: Point | null = null;
  for (const edge of edges) {
    if (!edge.drawn) {
      open = false;
      continue;
    }
    if (!open || last === null || !samePoint(last, edge.start)) {
      path += `M${number(edge.start.x)} ${number(edge.start.y)}`;
    }
    path += `L${number(edge.end.x)} ${number(edge.end.y)}`;
    last = edge.end;
    open = true;
  }
  return path === "" ? "" : `${path}${edges.every((edge) => edge.drawn) ? "Z" : ""}`;
}

function clampCut(cut: number, half: number): number {
  return Number.isFinite(cut) ? Math.max(0, Math.min(cut, half)) : 0;
}

function samePoint(left: Point, right: Point): boolean {
  return Math.abs(left.x - right.x) < 1e-6 && Math.abs(left.y - right.y) < 1e-6;
}

function number(value: number): string {
  const rounded = Math.round(value * 1000) / 1000;
  return String(Object.is(rounded, -0) ? 0 : rounded);
}
