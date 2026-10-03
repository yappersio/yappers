import { anatomyProps } from "../../../ui/anatomy";
// Horizon's mesh (the mockup's `meshSVG`, the sync card's drawing): you at
// the hub, the others on a flattened ring, each joined to you by a line in
// atmosphere blue (direct), a dashed amber line (through a relay) or a faint
// dotted one (connecting, or a device that is not online). Live links carry
// a light travelling from the peer to you (the mockup's SMIL pulses), drawn
// as small HTML dots moving by transform on the compositor, under the
// ambient policy (`decor`); the static frame shows none. Decoration only:
// the card around it states the same facts in words.

import { useRef } from "react";

import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";

export type MeshPath = "direct" | "relayed" | "faint";

export interface MeshPeer {
  id: string;
  path: MeshPath;
  /** A live link: a light runs along it. */
  live: boolean;
}

/** The drawing's box (`viewBox="0 0 100 104"`), its CSS size (`.sync svg.mesh`) and the hub. */
const VIEW = { w: 100, h: 104 } as const;
const BOX = { w: 96, h: 100 } as const;
const HUB = { x: 50, y: 52 } as const;
const RING = 38;

function meshPoint(index: number, count: number): { x: number; y: number } {
  const angle = -Math.PI / 2 + (index / Math.max(1, count)) * Math.PI * 2 + 0.35;
  return { x: HUB.x + RING * Math.cos(angle), y: HUB.y + RING * Math.sin(angle) * 0.86 };
}

const f1 = (value: number) => Math.round(value * 10) / 10;

/** A light's run: `2.2 + (i % 3) * 0.7` s, starting `i * 0.45` s in, fading in and out at its ends. */
function pulseAnimation(dot: Element, index: number, from: { x: number; y: number }): Animation {
  const duration = (2.2 + (index % 3) * 0.7) * 1000;
  const dx = ((HUB.x - from.x) * BOX.w) / VIEW.w;
  const dy = ((HUB.y - from.y) * BOX.h) / VIEW.h;
  const to = `translate(${f1(dx)}px, ${f1(dy)}px)`;
  return dot.animate(
    [
      { offset: 0, transform: "translate(0px, 0px)", opacity: 0 },
      { offset: 1 / 3, opacity: 1 },
      { offset: 2 / 3, opacity: 1 },
      { offset: 1, transform: to, opacity: 0 },
    ],
    { duration, delay: index * 450, iterations: Infinity, easing: "linear" },
  );
}

/** The lights of the live links; mounted afresh (keyed) whenever the live links change. */
function Lights({ peers }: { peers: readonly MeshPeer[] }) {
  const lights = useRef<HTMLSpanElement>(null);
  useAmbientLoop("decor", lights, (element) =>
    [...element.querySelectorAll<HTMLElement>('[data-part="light"]')].map((dot) => {
      const index = Number(dot.dataset.index);
      return pulseAnimation(dot, index, meshPoint(index, peers.length));
    }),
  );
  return (
    <span ref={lights} data-part="lights" className="hub-has-part hub-part-lights">
      {peers.map((peer, index) => {
        if (!peer.live) return null;
        const point = meshPoint(index, peers.length);
        return (
          <span
            key={peer.id}
            data-part="light"
            data-index={index}
            data-path={peer.path}
            style={{ left: `${f1((point.x * BOX.w) / VIEW.w)}px`, top: `${f1((point.y * BOX.h) / VIEW.h)}px` }} className="hub-has-part hub-part-light"
          />
        );
      })}
    </span>
  );
}

export function Mesh({ peers, part }: { peers: readonly MeshPeer[]; part: string }) {
  const liveKey = peers.map((peer, index) => (peer.live ? `${peer.id}:${index}` : "")).join("|");
  return (
    <span {...anatomyProps("span", {
"data-scope": "horizon-mesh",
"data-part": part,
"aria-hidden": "true"
})}>
      <svg viewBox={`0 0 ${VIEW.w} ${VIEW.h}`} focusable="false">
        {peers.map((peer, index) => {
          const point = meshPoint(index, peers.length);
          return (
            <path
              key={`line-${peer.id}`}
              data-part="line"
              data-path={peer.path}
              d={`M${HUB.x} ${HUB.y} L${f1(point.x)} ${f1(point.y)}`} className="hub-has-part hub-part-line"
            />
          );
        })}
        {peers.map((peer, index) => {
          const point = meshPoint(index, peers.length);
          return (
            <circle
              key={`node-${peer.id}`}
              data-part="node"
              data-path={peer.path}
              cx={f1(point.x)}
              cy={f1(point.y)}
              r={peer.path === "relayed" ? 4 : 4.5} className="hub-has-part hub-part-node"
            />
          );
        })}
        <circle data-part="hub-glow" cx={HUB.x} cy={HUB.y} r="11" className="hub-has-part hub-part-hub-glow" />
        <circle data-part="hub" cx={HUB.x} cy={HUB.y} r="6.5" className="hub-has-part hub-part-hub" />
        <circle data-part="hub-core" cx={HUB.x} cy={HUB.y} r="2.6" className="hub-has-part hub-part-hub-core" />
      </svg>
      {peers.some((peer) => peer.live) && <Lights key={liveKey} peers={peers} />}
    </span>
  );
}
