// What every link map states about its own picture (design-system 2.7), as
// pure functions over the nodes and edges it is given: the counts of its
// legend, the word for its state, the path of each node and the cut of a
// label that does not fit. Each style draws these facts its own way; none
// derives them itself, so no two looks (and no legend and picture) can
// disagree about the same map.

import type { DeviceState, LinkEdge, LinkNode, LinkPath } from "./decorSlots";

/**
 * The state a map is in, from the links its edges report:
 * `live`: this device holds a live link (direct or relayed) to `links` of them;
 * `connecting`: `links` are opening, none is up yet;
 * `idle`: people are here (or just left) but this device holds no link to any;
 * `waiting`: nobody but you;
 * `devices`: a map of your own devices (`count`, this one included), which
 * carry no link telemetry.
 */
export type LinkMapStatus =
  | { kind: "live"; links: number }
  | { kind: "connecting"; links: number }
  | { kind: "idle" }
  | { kind: "waiting" }
  | { kind: "devices"; count: number };

export interface LinkMapSummary {
  /** People other than you, drawn or not. */
  peers: number;
  /** Your own devices other than the one the map is about, drawn or not. */
  devices: number;
  /** Infrastructure servers: never people, never your devices. */
  servers: number;
  direct: number;
  relayed: number;
  connecting: number;
  /** People this device holds no link to: here, but with no session with them. */
  unlinked: number;
  status: LinkMapStatus;
}

/** A direct path beats a relayed one, and any live path beats one still opening. */
const PATH_RANK: Record<LinkPath, number> = { direct: 0, relayed: 1, connecting: 2 };

/** The best path among `edges` that touch `node` (a link map's edges all run to you), or `null`. */
function bestPath(node: LinkNode, edges: readonly LinkEdge[]): LinkPath | null {
  let best: LinkPath | null = null;
  for (const edge of edges) {
    if (edge.path === null || (edge.from !== node.id && edge.to !== node.id)) continue;
    if (best === null || PATH_RANK[edge.path] < PATH_RANK[best]) best = edge.path;
  }
  return best;
}

/**
 * The path a node is drawn with: the best of its edges, else its own `path`,
 * else none. A member with several devices is one node, direct if any of its
 * links is.
 */
export function nodePath(node: LinkNode, edges: readonly LinkEdge[]): LinkPath | null {
  return bestPath(node, edges) ?? node.path ?? null;
}

function connectedNode(node: LinkNode, edges: readonly LinkEdge[]): boolean {
  return edges.some((edge) => (edge.connected === true || edge.live) &&
    (edge.from === node.id || edge.to === node.id));
}

/**
 * The counts and the state of a map (pure); every node counts once, by its best path. A peer
 * that just left, held in place, still counts as somebody on the map: the map waits once it is
 * gone, when the panel's own "Waiting for peers" note does (`PEER_MAP_HOLD_MS`).
 */
export function summariseLinkMap(
  nodes: readonly LinkNode[],
  edges: readonly LinkEdge[],
): LinkMapSummary {
  const others = nodes.filter((node) => node.kind !== "self");
  let direct = 0;
  let relayed = 0;
  let connecting = 0;
  let unlinked = 0;
  let unknownLive = 0;
  for (const node of others) {
    const path = bestPath(node, edges);
    if (path === "direct") direct += 1;
    else if (path === "relayed") relayed += 1;
    else if (path === "connecting") connecting += 1;
    else if (connectedNode(node, edges)) unknownLive += 1;
    else if (node.kind === "peer") unlinked += 1;
  }
  const peers = others.filter((node) => node.kind === "peer").length;
  const devices = others.filter((node) => node.kind === "device").length;
  const servers = others.filter((node) => node.kind === "server").length;
  const links = direct + relayed + unknownLive;
  let status: LinkMapStatus;
  if (links > 0) status = { kind: "live", links };
  else if (connecting > 0) status = { kind: "connecting", links: connecting };
  else if (peers > 0) status = { kind: "idle" };
  else if (devices > 0) status = { kind: "devices", count: devices + 1 };
  else if (servers > 0) status = { kind: "live", links: servers };
  else status = { kind: "waiting" };
  return { peers, devices, servers, direct, relayed, connecting, unlinked, status };
}

// ---------------------------------------------------------------------------
// What assistive technology hears: the picture's facts as a list.

/** A style's words for how a node is reached, from its catalog. */
export interface LinkMapWords {
  direct: string;
  relayed: string;
  connecting: string;
  /** A person who is here but with whom this device holds no live link. */
  online: string;
  /** One of your own devices. */
  device: string;
  /** A device's state, said for one that is not active. */
  state: (state: DeviceState) => string;
}

export interface LinkNodeFact {
  id: string;
  label: string;
  /** What is said after the label ("direct, 37 ms"); empty for you. */
  note: string;
}

/**
 * Every node of the picture and how it is reached (pure). A peer that just
 * left (held in place as `inactive`) is not said: it is no longer here.
 */
export function linkMapFacts(
  nodes: readonly LinkNode[],
  edges: readonly LinkEdge[],
  words: LinkMapWords,
): LinkNodeFact[] {
  return nodes.flatMap((node) => {
    if (node.kind === "peer" && node.state === "inactive") return [];
    if (node.kind === "self") return [{ id: node.id, label: node.label, note: "" }];
    const said: string[] = [];
    if (node.kind === "device") {
      said.push(words.device);
      if (node.state !== undefined && node.state !== "active") said.push(words.state(node.state));
    }
    const path = nodePath(node, edges);
    if (path !== null) said.push(words[path]);
    else if (node.kind === "peer" && !connectedNode(node, edges)) said.push(words.online);
    if (node.detail !== undefined) said.push(node.detail);
    return [{ id: node.id, label: node.label, note: said.join(", ") }];
  });
}

// ---------------------------------------------------------------------------
// Labels.

/** A node's label as a style draws it, cut to fit; a device's in the middle, by its tail. */
export function linkLabel(node: LinkNode, max: number): string {
  return truncateLinkLabel(node.label, max, node.kind === "device" ? "ends" : "start");
}

/** Columns a grapheme takes in a label: East Asian wide characters and emoji take two. */
function columnsOf(grapheme: string): number {
  const point = grapheme.codePointAt(0) ?? 0;
  const wide =
    (point >= 0x1100 && point <= 0x115f) ||
    (point >= 0x2e80 && point <= 0xa4cf) ||
    (point >= 0xac00 && point <= 0xd7a3) ||
    (point >= 0xf900 && point <= 0xfaff) ||
    (point >= 0xfe30 && point <= 0xfe6f) ||
    (point >= 0xff00 && point <= 0xff60) ||
    (point >= 0xffe0 && point <= 0xffe6) ||
    (point >= 0x1f300 && point <= 0x1faff) ||
    (point >= 0x20000 && point <= 0x3fffd);
  return wide ? 2 : 1;
}

/** One splitter for every label (a map cuts dozens a render); `null` where the engine has none. */
const graphemeSplitter =
  typeof Intl.Segmenter === "function"
    ? new Intl.Segmenter(undefined, { granularity: "grapheme" })
    : null;

function graphemesOf(text: string): string[] {
  if (graphemeSplitter === null) return Array.from(text);
  return Array.from(graphemeSplitter.segment(text), (part) => part.segment);
}

/** How many columns a label takes. */
export function labelColumns(label: string): number {
  return graphemesOf(label).reduce((sum, grapheme) => sum + columnsOf(grapheme), 0);
}

/**
 * A label cut to at most `max` columns with an ellipsis (an SVG text has no
 * CSS ellipsis). `keep: "start"` keeps the head; `"ends"` keeps both ends and
 * cuts the middle, for labels whose tail tells them apart (a device's short
 * id). Graphemes are never split, and a label that fits comes back as it is.
 */
export function truncateLinkLabel(
  label: string,
  max: number,
  keep: "start" | "ends" = "start",
): string {
  const text = label.trim();
  if (labelColumns(text) <= max) return text;
  const parts = graphemesOf(text);
  const widths = parts.map(columnsOf);
  const room = Math.max(0, max - 1);
  const headRoom = keep === "start" ? room : Math.ceil(room / 2);
  const tailRoom = room - headRoom;
  let head = "";
  let used = 0;
  for (let index = 0; index < parts.length && used + widths[index] <= headRoom; index += 1) {
    head += parts[index];
    used += widths[index];
  }
  let tail = "";
  used = 0;
  for (let index = parts.length - 1; index >= 0 && used + widths[index] <= tailRoom; index -= 1) {
    tail = parts[index] + tail;
    used += widths[index];
  }
  return `${head}\u2026${tail}`;
}
