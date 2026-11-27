// Pixel City's link map (design-system 4.5 "Link map"): sprite nodes joined
// by pixel wires -- people as their 12 x 12 sprites, you framed in ink, a
// device as a little computer -- direct wires solid in go green, relayed
// ones dotted amber, connecting ones dotted grey. Along a live wire (a voice
// link in the connected state) a 2 x 2 packet steps from you to the peer in
// 8 steps (640 ms, ambient); Home's and Devices' maps are static. Nodes
// stand where the shared layout puts them (`layoutLinkMap`); a person who is
// here without a link has no wire. The picture is `aria-hidden`; the same
// facts, with how each node is reached, are a list for assistive technology.

import { useRef, type CSSProperties } from "react";
import { useStore } from "zustand";

import { useI18n } from "../../../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { DecorSlotProps } from "../../../theme/decorSlots";
import { layoutLinkMap, type LinkMapFrame } from "../../../theme/linkMapLayout";
import { linkLabel, linkMapFacts } from "../../../theme/linkMapModel";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubVisuallyHidden } from "../../../ui/primitive/HubVisuallyHidden";
import { avatarSprite } from "../art/renderAvatar";
import { isPixelLook } from "../palettes";
import { PixelSprite } from "./PixelSprite";

/**
 * The drawing's box, the field in it (its top row of blocks and its bottom row, with their labels,
 * stay inside the box), and its blocks: a 24 px sprite (12 cells of `--hub-px`) with a 14 px
 * label under it, at most 6 columns of it.
 */
export const LINK_MAP_FRAME: LinkMapFrame = {
  box: { w: 238, h: 156 },
  field: { x: 0, y: 0, w: 238, h: 148 },
  nodeR: 12,
  selfR: 12,
  labelGap: 2,
  labelH: 14,
  labelChars: 6,
  selfChars: 4,
  charW: 6.6,
};
const { box: BOX, labelChars: LABEL_CHARS } = LINK_MAP_FRAME;
/** A packet's trip along a wire (the traffic motif's 8 steps, 640 ms). */
const PACKET_MS = 640;
const PACKET_STEPS = 8;

const DEVICE = {
  palette: { k: "#193040", B: "#63a2dc", b: "#93c1ea", s: "#56697a" },
  rows: ["kkkkkkkkkkkk", "kBBBBBBBBBBk", "kBbBBBBBBBBk", "kBBBBBBBBBBk", "kBBBBBBBBBBk", "kBBBBBBBBBBk", "kkkkkkkkkkkk", "....ssss....", "..ssssssss.."],
};

/** A little server rack: two lit bays in a dark case. */
const SERVER = {
  palette: { k: "#193040", B: "#63a2dc", s: "#56697a" },
  rows: ["kkkkkkkkkkkk", "kssssssssssk", "ksBBBBBBBBsk", "kssssssssssk", "ksBBBBBBBBsk", "kssssssssssk", "kkkkkkkkkkkk", "....ssss....", "..ssssssss.."],
};

type Point = { x: number; y: number };

function Packet({ from, to }: { from: Point; to: Point }) {
  const ref = useRef<HTMLElement>(null);
  useAmbientLoop("decor", ref, (element) => [
    element.animate(
      [{ transform: `translate(${from.x}px, ${from.y}px)` }, { transform: `translate(${to.x}px, ${to.y}px)` }],
      { duration: PACKET_MS, iterations: Infinity, easing: `steps(${PACKET_STEPS}, jump-end)` },
    ),
  ]);
  return <i ref={ref} data-scope="link-map" data-part="packet" style={{ transform: `translate(${from.x}px, ${from.y}px)` }}
    className="hub-has-scope hub-scope-link-map hub-has-part hub-part-packet"
  />;
}

export function LinkMap({ nodes, edges, focusId, layout = "centre" }: DecorSlotProps["LinkMap"]) {
  const { messages } = useI18n();
  const text = messages.experiencePixel.linkMap;
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const pixelLook = isPixelLook(look) ? look : "pixel-light";
  const words = {
    direct: text.pathDirect,
    relayed: text.pathRelayed,
    connecting: text.pathConnecting,
    online: text.pathOnline,
    device: text.yourDevice,
    state: messages.dock.deviceState,
  };
  const placed = layoutLinkMap(nodes, LINK_MAP_FRAME, layout).nodes;
  const at = (id: string): Point | null => {
    const found = placed.find((node) => node.id === id);
    return found === undefined ? null : { x: Math.round(found.x), y: Math.round(found.y) };
  };
  const wires = edges.flatMap((edge) => {
    const from = at(edge.from);
    const to = at(edge.to);
    return from === null || to === null ? [] : [{ edge, from, to }];
  });
  return (
    <figure data-scope="link-map" data-part="root" data-live={edges.some((edge) => edge.live) ? "" : undefined}
      className="hub-has-scope hub-scope-link-map hub-has-part hub-part-root"
    >
      <svg
        data-scope="link-map"
        data-part="wires"
        viewBox={`0 0 ${BOX.w} ${BOX.h}`}
        shapeRendering="crispEdges"
        aria-hidden="true"
        focusable="false"
        className="hub-has-scope hub-scope-link-map hub-has-part hub-part-wires"
      >
        {wires.map(({ edge, from, to }) => (
          <line
            key={`${edge.from}-${edge.to}`}
            data-scope="link-map"
            data-part="edge"
            data-path={edge.path ?? "unknown"}
            x1={from.x}
            y1={from.y}
            x2={to.x}
            y2={to.y}
            className="hub-has-scope hub-scope-link-map hub-has-part hub-part-edge"
          />
        ))}
      </svg>
      <div data-scope="link-map" data-part="nodes" aria-hidden="true"
        className="hub-has-scope hub-scope-link-map hub-has-part hub-part-nodes"
      >
        {placed.map((node) => {
          const style = { "--_x": `${Math.round(node.x)}px`, "--_y": `${Math.round(node.y)}px` } as CSSProperties;
          if (node.kind === "more") {
            return (
              <span key={node.id} data-scope="link-map" data-part="more" style={style}
                className="hub-has-scope hub-scope-link-map hub-has-part hub-part-more"
              >
                {text.more(node.count)}
              </span>
            );
          }
          const sprite = node.node.kind === "device" ? DEVICE
            : node.node.kind === "server" ? SERVER
              : avatarSprite(node.id, pixelLook);
          return (
            <span
              key={node.id}
              data-scope="link-map"
              data-part="node"
              data-kind={node.node.kind}
              data-path={node.node.path}
              data-state={node.node.state}
              data-focused={node.id === focusId ? "" : undefined}
              style={style}
              className="hub-has-scope hub-scope-link-map hub-has-part hub-part-node"
            >
              <PixelSprite sprite={sprite} />
              <span data-scope="link-map" data-part="label" data-user-text=""
                className="hub-has-scope hub-scope-link-map hub-has-part hub-part-label"
              >
                {node.node.kind === "self" ? text.you : linkLabel(node.node, LABEL_CHARS)}
              </span>
            </span>
          );
        })}
      </div>
      <div data-scope="link-map" data-part="packets" aria-hidden="true"
        className="hub-has-scope hub-scope-link-map hub-has-part hub-part-packets"
      >
        {wires
          .filter(({ edge }) => edge.live)
          .map(({ edge, from, to }) => (
            <Packet key={`${edge.from}-${edge.to}-${from.x},${from.y}-${to.x},${to.y}`} from={from} to={to} />
          ))}
      </div>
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
