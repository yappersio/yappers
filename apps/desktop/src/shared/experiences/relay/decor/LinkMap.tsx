// Relay's link map (design-system 4.6 "Link map"; the mockup's `.linkmap`):
// a poster schematic on the reading ink with a 1 px edge -- "LINK MAP" and a
// state word along the top (`summariseLinkMap`: "LIVE 4" while this device
// holds four links, "IDLE" while people are here and none is up, "WAITING"
// while nobody is, the count of devices on a map of your own), peers as 10 px
// squares in their colours, you as the lime square with an ink core, lime
// lines to direct peers, a dashed amber path through a diamond "RELAY" node
// to relayed ones, none to a person who is here without a link, Fira 8 px
// labels, and a legend with the real counts. Nodes stand where the shared
// layout puts them (`layoutLinkMap`, in the field between the state row and
// the legend, at most as many as fit without their labels touching, then
// "+N MORE" in the corner); only the edges take Relay's shape. The relay
// diamond sits on the relayed peers' side of you, on the spot along the way
// that hides least (its label goes when none hides nothing). Along live edges
// (voice links in the connected state) dots flow outward like the concept's
// dashed packets: a strip of dots per segment, translated two periods per
// loop (lime on direct, amber on relayed). The picture is `aria-hidden`; the
// same facts, with how each node is reached, are a list for assistive
// technology.

import { useLayoutEffect, useRef, useState, type CSSProperties } from "react";

import { useI18n } from "../../../../i18n/I18nProvider";
import type { MessageCatalog } from "../../../../i18n/types";
import type { DecorSlotProps, LinkEdge } from "../../../theme/decorSlots";
import {
  blockOf,
  layoutLinkMap,
  type LinkMapFrame,
  type PlacedLinkNode,
} from "../../../theme/linkMapLayout";
import {
  linkLabel,
  linkMapFacts,
  summariseLinkMap,
  type LinkMapStatus,
} from "../../../theme/linkMapModel";
import { fnv1a32 } from "../../../ui/art/seed";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubVisuallyHidden } from "../../../ui/primitive/HubVisuallyHidden";
import { RELAY_DARK_PALETTE } from "../palettes";
import { PACKET_MS, RELAY_PACKET_MS } from "../portal/curves";

/**
 * The drawing's box (the mockup's 238 x 156 inside its 1 px edge), the field between the
 * state row (to y 19) and the legend (from y 139) that nodes stand in, Fira 8 px labels, and
 * the mockup's "+N MORE" in the lower right corner (its right edge at 12 px from the box's).
 */
export const LINK_MAP_FRAME: LinkMapFrame = {
  box: { w: 238, h: 156 },
  field: { x: 0, y: 11, w: 238, h: 124 },
  more: { x: 226, y: 126 },
  nodeR: 5,
  selfR: 7,
  labelGap: 6,
  labelH: 8,
  labelChars: 6,
  selfChars: 4,
  charW: 5.5,
};
const { box: BOX, labelChars: LABEL_CHARS } = LINK_MAP_FRAME;
/** The field and "+N" corner the design frame keeps, at the measured width. */
const FIELD = LINK_MAP_FRAME.field;
const MORE = LINK_MAP_FRAME.more;
/** A wider box may show more of a name: one more column for each 40 px past the design box. */
const LABEL_STEP = 40;
const LABEL_MAX = 10;
/** The 1 px edge either side of the drawing. */
const EDGE = 2;

/** Relay's frame at a measured drawing width: the design height, the width the root holds. */
export function relayFrame(w: number): LinkMapFrame {
  const width = Math.max(1, Math.round(w * 100) / 100);
  return {
    ...LINK_MAP_FRAME,
    box: { w: width, h: BOX.h },
    field: FIELD === undefined ? undefined : { ...FIELD, w: width },
    more: MORE === undefined ? undefined : { ...MORE, x: Math.max(0, width - (BOX.w - MORE.x)) },
    labelChars: Math.min(LABEL_MAX, LABEL_CHARS + Math.max(0, Math.floor((width - BOX.w) / LABEL_STEP))),
  };
}

/** How far from you towards the relayed peers the diamond sits, and how far it steps off that line. */
const RELAY_ALONG = 0.55;
const RELAY_ASIDE = 12;
/** The flowing dots: one per period (the concept's `2 16` and `2 18` dashes). */
const DIRECT_PERIOD = 18;
const RELAY_PERIOD = 20;

type Point = { x: number; y: number };

function point(placed: readonly PlacedLinkNode[], id: string): Point | null {
  const found = placed.find((node) => node.id === id);
  return found === undefined ? null : { x: found.x, y: found.y };
}

/** A peer's colour: the pack's person colour of its id (the identicon's). */
function personColour(id: string): string {
  const people = RELAY_DARK_PALETTE.people;
  return people[fnv1a32(id) % people.length].ink;
}

/** Where the diamond may sit: how far along the way and how far aside, in order of preference. */
const RELAY_ALONG_STEPS = [RELAY_ALONG, 0.45, 0.65, 0.35, 0.75, 0.25] as const;
const RELAY_ASIDE_STEPS = [RELAY_ASIDE, -RELAY_ASIDE, 0, 20, -20] as const;

/**
 * Where the relay diamond may sit, best first: past the middle of the way
 * from you to the relayed peers (their centroid), stepped aside so the path
 * visibly bends through it; then the other spots along the way.
 */
export function relaySpots(self: Point, relayedPeers: readonly Point[]): Point[] {
  const target = {
    x: relayedPeers.reduce((sum, peer) => sum + peer.x, 0) / relayedPeers.length,
    y: relayedPeers.reduce((sum, peer) => sum + peer.y, 0) / relayedPeers.length,
  };
  const dx = target.x - self.x;
  const dy = target.y - self.y;
  const length = Math.hypot(dx, dy) || 1;
  return RELAY_ALONG_STEPS.flatMap((along) =>
    RELAY_ASIDE_STEPS.map((aside) => ({
      x: Math.round(self.x + dx * along - (dy / length) * aside),
      y: Math.round(self.y + dy * along + (dx / length) * aside),
    })),
  );
}

/** The diamond, bare (14 px) or with its label above it (28 px wide, from 19 above its centre). */
const RELAY_DIAMOND = { w: 14, up: 7, down: 7 } as const;
const RELAY_LABELLED = { w: 28, up: 19, down: 7 } as const;

/** How near a diamond may sit to a direct line: it would read as being on it. */
const RELAY_LINE_GAP = 9;

function distanceToSegment(spot: Point, a: Point, b: Point): number {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const length = dx * dx + dy * dy;
  const along = length === 0 ? 0 : ((spot.x - a.x) * dx + (spot.y - a.y) * dy) / length;
  const t = Math.max(0, Math.min(1, along));
  return Math.hypot(spot.x - (a.x + t * dx), spot.y - (a.y + t * dy));
}

/**
 * What a diamond of `size` at `spot` would cover: the area it shares with every node's block
 * (its label with it), a direct line it sits on, and the state row and legend beyond the field.
 * Zero is a spot that hides nothing.
 */
function relayCost(
  spot: Point,
  placed: readonly PlacedLinkNode[],
  lines: readonly (readonly [Point, Point])[],
  size: typeof RELAY_LABELLED | typeof RELAY_DIAMOND,
  frame: LinkMapFrame,
): number {
  let cost = 0;
  const field = frame.field;
  const top = spot.y - size.up;
  const bottom = spot.y + size.down;
  if (field !== undefined && (top < field.y || bottom > field.y + field.h)) cost += 10_000;
  cost += lines.filter(([a, b]) => distanceToSegment(spot, a, b) < RELAY_LINE_GAP).length * 200;
  for (const node of placed) {
    const block = blockOf(frame, node.kind === "node" && node.node.kind === "self");
    const across =
      Math.min(node.x + block.w / 2, spot.x + size.w / 2) -
      Math.max(node.x - block.w / 2, spot.x - size.w / 2);
    const down = Math.min(node.y + block.down, bottom) - Math.max(node.y - block.up, top);
    if (across > 0 && down > 0) cost += across * down;
  }
  return cost;
}

/** The first of `spots` that costs least (`relayCost`). */
function cheapest(
  spots: readonly Point[],
  cost: (spot: Point) => number,
): { spot: Point; cost: number } | null {
  let best: { spot: Point; cost: number } | null = null;
  for (const spot of spots) {
    const spent = cost(spot);
    if (best === null || spent < best.cost) best = { spot, cost: spent };
    if (spent === 0) break;
  }
  return best;
}

/** The path an edge takes: straight, or through the relay diamond. */
function edgePoints(edge: LinkEdge, from: Point, to: Point, relay: Point | null): Point[] {
  return edge.path === "relayed" && relay !== null ? [from, relay, to] : [from, to];
}

/** Dots flowing from `from` to `to`, two periods per loop (ambient `decor`). */
function Flow({ from, to, relayed }: { from: Point; to: Point; relayed: boolean }) {
  const ref = useRef<HTMLSpanElement>(null);
  const period = relayed ? RELAY_PERIOD : DIRECT_PERIOD;
  const length = Math.hypot(to.x - from.x, to.y - from.y);
  const angle = (Math.atan2(to.y - from.y, to.x - from.x) * 180) / Math.PI;
  useAmbientLoop("decor", ref, (element) => [
    element.animate([{ transform: "translateX(0px)" }, { transform: `translateX(${2 * period}px)` }], {
      duration: relayed ? RELAY_PACKET_MS : PACKET_MS,
      iterations: Infinity,
    }),
  ]);
  const strip = { left: from.x, top: from.y, width: length, transform: `rotate(${angle}deg)`, "--_period": `${period}px` };
  return (
    <span data-scope="link-map" data-part="flow" data-path={relayed ? "relayed" : "direct"} style={strip as CSSProperties}
      className="hub-has-scope hub-scope-link-map hub-has-part hub-part-flow"
    >
      <span ref={ref} data-scope="link-map" data-part="flow-dots" style={{ left: -2 * period, width: length + 2 * period }}
        className="hub-has-scope hub-scope-link-map hub-has-part hub-part-flow-dots"
      />
    </span>
  );
}

/** The state row's word. */
export function statusWord(
  status: LinkMapStatus,
  text: MessageCatalog["experienceRelay"]["linkMap"]["status"],
): string {
  switch (status.kind) {
    case "live":
      return text.live(status.links);
    case "connecting":
      return text.connecting;
    case "idle":
      return text.idle;
    case "waiting":
      return text.waiting;
    case "devices":
      return text.devices(status.count);
  }
}

export function LinkMap({ nodes, edges, focusId, layout = "centre" }: DecorSlotProps["LinkMap"]) {
  const { messages } = useI18n();
  const text = messages.experienceRelay.linkMap;
  const words = {
    direct: text.pathDirect,
    relayed: text.pathRelayed,
    connecting: text.pathConnecting,
    online: text.pathOnline,
    device: text.yourDevice,
    state: messages.dock.deviceState,
  };
  const root = useRef<HTMLElement>(null);
  const [width, setWidth] = useState(BOX.w);
  useLayoutEffect(() => {
    const element = root.current;
    if (element === null) return;
    const read = () => {
      const next = element.clientWidth > 0 ? element.clientWidth - EDGE : BOX.w;
      setWidth((current) => (Math.abs(current - next) < 0.5 ? current : next));
    };
    read();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(read);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  const w = Math.max(1, width);
  const frame = relayFrame(w);
  const placed = layoutLinkMap(nodes, frame, layout).nodes;
  const summary = summariseLinkMap(nodes, edges);
  const others = summary.peers + summary.devices;
  const selfId = nodes.find((node) => node.kind === "self")?.id ?? null;
  const self = selfId === null ? null : point(placed, selfId);
  const relayedPeers = edges
    .filter((edge) => edge.path === "relayed")
    .flatMap((edge) => {
      const peer = point(placed, edge.from === selfId ? edge.to : edge.from);
      return peer === null ? [] : [peer];
    });
  // The diamond takes the spot that hides least; with its label if a spot hides nothing, else bare.
  const spots = self === null || relayedPeers.length === 0 ? [] : relaySpots(self, relayedPeers);
  const lines = edges.flatMap((edge) => {
    const from = point(placed, edge.from);
    const to = point(placed, edge.to);
    return edge.path === "relayed" || from === null || to === null ? [] : [[from, to] as const];
  });
  const labelled = cheapest(spots, (spot) => relayCost(spot, placed, lines, RELAY_LABELLED, frame));
  const bare = cheapest(spots, (spot) => relayCost(spot, placed, lines, RELAY_DIAMOND, frame));
  const showLabel = labelled !== null && labelled.cost === 0;
  const relay = (showLabel ? labelled : bare)?.spot ?? null;
  const drawn = edges.flatMap((edge) => {
    const from = point(placed, edge.from);
    const to = point(placed, edge.to);
    return from === null || to === null ? [] : [{ edge, points: edgePoints(edge, from, to, relay) }];
  });
  return (
    <figure ref={root} data-scope="link-map" data-part="root" data-status={summary.status.kind}
      className="hub-has-scope hub-scope-link-map hub-has-part hub-part-root"
    >
      <div data-scope="link-map" data-part="top" aria-hidden="true"
        className="hub-has-scope hub-scope-link-map hub-has-part hub-part-top"
      >
        <span>{text.title}</span>
        <b>{statusWord(summary.status, text.status)}</b>
      </div>
      <svg data-scope="link-map" data-part="drawing" viewBox={`0 0 ${w} ${BOX.h}`} aria-hidden="true" focusable="false"
        className="hub-has-scope hub-scope-link-map hub-has-part hub-part-drawing"
      >
        {others === 0 && (
          <g data-scope="link-map" data-part="waiting"
            className="hub-has-scope hub-scope-link-map hub-has-part hub-part-waiting"
          >
            <circle cx={w / 2} cy={78} r={26} data-ring="inner" />
            <circle cx={w / 2} cy={78} r={48} data-ring="outer" />
            <text x={w / 2} y={140} textAnchor="middle" data-part="label"
              className="hub-has-part hub-part-label"
            >
              {text.waiting}
            </text>
          </g>
        )}
        {drawn.map(({ edge, points }) => (
          <polyline
            key={`${edge.from}-${edge.to}`}
            data-scope="link-map"
            data-part="edge"
            data-path={edge.path ?? "unknown"}
            points={points.map((spot) => `${spot.x},${spot.y}`).join(" ")}
            className="hub-has-scope hub-scope-link-map hub-has-part hub-part-edge"
          />
        ))}
        {relay !== null && summary.relayed > 0 && (
          <g data-scope="link-map" data-part="relay"
            className="hub-has-scope hub-scope-link-map hub-has-part hub-part-relay"
          >
            <path d={`M${relay.x} ${relay.y - 7}l7 7l-7 7l-7 -7Z`} />
            {showLabel && (
              <text x={relay.x} y={relay.y - 12} textAnchor="middle" data-part="label"
                className="hub-has-part hub-part-label"
              >
                {text.relay}
              </text>
            )}
          </g>
        )}
        {placed.map((node) =>
          node.kind === "more" ? (
            <text
              key={node.id}
              x={node.x}
              y={node.y}
              textAnchor="end"
              data-scope="link-map"
              data-part="label"
              className="hub-has-scope hub-scope-link-map hub-has-part hub-part-label"
            >
              {text.more(node.count)}
            </text>
          ) : node.node.kind === "self" ? (
            <g
              key={node.id}
              data-scope="link-map"
              data-part="node"
              data-kind="self"
              data-state={node.node.state}
              className="hub-has-scope hub-scope-link-map hub-has-part hub-part-node"
            >
              <path d={`M${node.x - 7} ${node.y - 7}h14v14h-14Z`} data-part="self"
                className="hub-has-part hub-part-self"
              />
              <path d={`M${node.x - 2.5} ${node.y - 2.5}h5v5h-5Z`} data-part="core"
                className="hub-has-part hub-part-core"
              />
              <text x={node.x} y={node.y + 21} textAnchor="middle" data-part="label" data-kind="self"
                className="hub-has-part hub-part-label"
              >
                {text.you}
              </text>
            </g>
          ) : (
            <g
              key={node.id}
              data-scope="link-map"
              data-part="node"
              data-kind={node.node.kind}
              data-path={node.node.path}
              data-state={node.node.state}
              data-focused={node.id === focusId ? "" : undefined}
              style={{ "--relay-node": personColour(node.id) } as CSSProperties}
              className="hub-has-scope hub-scope-link-map hub-has-part hub-part-node"
            >
              <path d={`M${node.x - 5} ${node.y - 5}h10v10h-10Z`} data-part="square"
                className="hub-has-part hub-part-square"
              />
              <text x={node.x} y={node.y + 17} textAnchor="middle" data-part="label" data-user-text=""
                className="hub-has-part hub-part-label"
              >
                {linkLabel(node.node, frame.labelChars)}
              </text>
            </g>
          ),
        )}
      </svg>
      <div data-scope="link-map" data-part="packets" aria-hidden="true"
        className="hub-has-scope hub-scope-link-map hub-has-part hub-part-packets"
      >
        {drawn
          .filter(({ edge }) => edge.live)
          .flatMap(({ edge, points }) =>
            points.slice(1).map((to, index) => {
              const from = points[index];
              // Keyed by the segment's geometry: a moved node or a changed path rebuilds its flow.
              const key = `${edge.from}-${edge.to}-${edge.path}-${from.x},${from.y}-${to.x},${to.y}`;
              return <Flow key={key} from={from} to={to} relayed={edge.path === "relayed"} />;
            }),
          )}
      </div>
      {others > 0 && summary.status.kind !== "devices" && (
        <div data-scope="link-map" data-part="legend" aria-hidden="true"
          className="hub-has-scope hub-scope-link-map hub-has-part hub-part-legend"
        >
          <span>
            <i data-path="direct" />
            {text.direct(summary.direct)}
          </span>
          <span>
            <i data-path="relayed" />
            {text.relayed(summary.relayed)}
          </span>
        </div>
      )}
      <HubVisuallyHidden as="ul">
        {linkMapFacts(nodes, edges, words).map((fact) => (
          <li key={fact.id}>
            <span data-user-text="">{fact.label}</span>
            {fact.note !== "" && `, ${fact.note}`}
          </li>
        ))}
      </HubVisuallyHidden>
    </figure>
  );
}
