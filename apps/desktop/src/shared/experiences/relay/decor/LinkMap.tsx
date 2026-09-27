// Relay's link map (design-system 4.6 "Link map"; the mockup's `.linkmap`):
// a poster schematic on the reading ink with a 1 px edge -- "LINK MAP" and
// "LIVE" (or "IDLE") along the top, peers as 10 px squares in their colours,
// you as the lime square with an ink core, lime lines to direct peers, a
// dashed amber path through a diamond "RELAY" node to relayed ones, Fira 8 px
// labels, and a legend with the real counts. Nodes stand where the shared
// layout puts them (`layoutLinkMap`); only the edges take Relay's shape, and
// the relay diamond sits on the relayed peers' side of you. Along live edges
// (voice links in the connected state) dots flow outward like the concept's
// dashed packets: a strip of dots per segment, translated two periods per
// loop (lime on direct, amber on relayed). The picture is `aria-hidden`; the
// same facts, with each peer's path, are a list for assistive technology.

import { useRef, type CSSProperties } from "react";

import { useI18n } from "../../../../i18n/I18nProvider";
import type { DecorSlotProps, LinkEdge } from "../../../theme/decorSlots";
import { layoutLinkMap, type PlacedLinkNode } from "../../../theme/linkMapLayout";
import { userTextLang } from "../../../theme/userTextLang";
import { fnv1a32 } from "../../../ui/art/seed";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubVisuallyHidden } from "../../../ui/primitive/HubVisuallyHidden";
import { RELAY_DARK_PALETTE } from "../palettes";
import { PACKET_MS, RELAY_PACKET_MS } from "../portal/curves";

/** The drawing's box (the mockup's 238 x 156 inside its 1 px edge). */
const BOX = { w: 238, h: 156 } as const;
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

/**
 * The relay diamond: past the middle of the way from you to the relayed
 * peers (their centroid), stepped aside so the path visibly bends through it.
 */
export function relayPoint(self: Point, relayedPeers: readonly Point[]): Point {
  const target = {
    x: relayedPeers.reduce((sum, peer) => sum + peer.x, 0) / relayedPeers.length,
    y: relayedPeers.reduce((sum, peer) => sum + peer.y, 0) / relayedPeers.length,
  };
  const dx = target.x - self.x;
  const dy = target.y - self.y;
  const length = Math.hypot(dx, dy) || 1;
  return {
    x: Math.round(self.x + dx * RELAY_ALONG - (dy / length) * RELAY_ASIDE),
    y: Math.round(self.y + dy * RELAY_ALONG + (dx / length) * RELAY_ASIDE),
  };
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
    <span data-scope="link-map" data-part="flow" data-path={relayed ? "relayed" : "direct"} style={strip as CSSProperties}>
      <span ref={ref} data-scope="link-map" data-part="flow-dots" style={{ left: -2 * period, width: length + 2 * period }} />
    </span>
  );
}

export function LinkMap({ nodes, edges, focusId, layout = "centre" }: DecorSlotProps["LinkMap"]) {
  const { messages } = useI18n();
  const text = messages.experienceRelay.linkMap;
  const pathText = { direct: text.pathDirect, relayed: text.pathRelayed, connecting: text.pathConnecting } as const;
  const placed = layoutLinkMap(nodes, BOX, layout).nodes;
  const direct = edges.filter((edge) => edge.path === "direct").length;
  const relayed = edges.filter((edge) => edge.path === "relayed").length;
  const live = edges.some((edge) => edge.live);
  // Device links report no path: their map shows no path counts at all.
  const pathsKnown = edges.some((edge) => edge.path !== null);
  const peers = nodes.filter((node) => node.kind !== "self").length;
  const selfId = nodes.find((node) => node.kind === "self")?.id ?? null;
  const self = selfId === null ? null : point(placed, selfId);
  const relayedPeers = edges
    .filter((edge) => edge.path === "relayed")
    .flatMap((edge) => {
      const peer = point(placed, edge.from === selfId ? edge.to : edge.from);
      return peer === null ? [] : [peer];
    });
  const relay = self === null || relayedPeers.length === 0 ? null : relayPoint(self, relayedPeers);
  const drawn = edges.flatMap((edge) => {
    const from = point(placed, edge.from);
    const to = point(placed, edge.to);
    return from === null || to === null ? [] : [{ edge, points: edgePoints(edge, from, to, relay) }];
  });
  return (
    <figure data-scope="link-map" data-part="root" data-live={live ? "" : undefined}>
      <div data-scope="link-map" data-part="top" aria-hidden="true">
        <span>{text.title}</span>
        <b>{live ? text.live : text.idle}</b>
      </div>
      <svg data-scope="link-map" data-part="drawing" viewBox={`0 0 ${BOX.w} ${BOX.h}`} aria-hidden="true" focusable="false">
        {peers === 0 && (
          <g data-scope="link-map" data-part="waiting">
            <circle cx={BOX.w / 2} cy={78} r={26} data-ring="inner" />
            <circle cx={BOX.w / 2} cy={78} r={48} data-ring="outer" />
            <text x={BOX.w / 2} y={140} textAnchor="middle" data-part="label">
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
          />
        ))}
        {relay !== null && relayed > 0 && (
          <g data-scope="link-map" data-part="relay">
            <path d={`M${relay.x} ${relay.y - 7}l7 7l-7 7l-7 -7Z`} />
            <text x={relay.x} y={relay.y - 12} textAnchor="middle" data-part="label">
              {text.relay}
            </text>
          </g>
        )}
        {placed.map((node) =>
          node.kind === "more" ? (
            <text key={node.id} x={node.x} y={node.y + 3} textAnchor="middle" data-scope="link-map" data-part="label">
              {text.more(node.count)}
            </text>
          ) : node.node.kind === "self" ? (
            <g key={node.id} data-scope="link-map" data-part="node" data-kind="self">
              <path d={`M${node.x - 7} ${node.y - 7}h14v14h-14Z`} data-part="self" />
              <path d={`M${node.x - 2.5} ${node.y - 2.5}h5v5h-5Z`} data-part="core" />
              <text x={node.x} y={node.y + 21} textAnchor="middle" data-part="label" data-kind="self">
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
            >
              <path d={`M${node.x - 5} ${node.y - 5}h10v10h-10Z`} data-part="square" />
              <text x={node.x} y={node.y + 17} textAnchor="middle" data-part="label" lang={userTextLang(node.node.label)}>
                {node.node.label}
              </text>
            </g>
          ),
        )}
      </svg>
      <div data-scope="link-map" data-part="packets" aria-hidden="true">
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
      {pathsKnown && (
        <div data-scope="link-map" data-part="legend" aria-hidden="true">
          <span>
            <i data-path="direct" />
            {text.direct(direct)}
          </span>
          <span>
            <i data-path="relayed" />
            {text.relayed(relayed)}
          </span>
        </div>
      )}
      <HubVisuallyHidden as="ul">
        {nodes.map((node) => (
          <li key={node.id}>
            <span lang={userTextLang(node.label)}>{node.label}</span>
            {node.kind !== "self" && node.path !== undefined && `, ${pathText[node.path]}`}
          </li>
        ))}
      </HubVisuallyHidden>
    </figure>
  );
}
