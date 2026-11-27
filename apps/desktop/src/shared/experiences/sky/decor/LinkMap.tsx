// Open Sky's link map (design-system 2.7, 4.1 "Link map"): flight lines
// between round windows on a pale sky card. Nodes keep the shared layout
// (`layoutLinkMap`); edges become arcs, dotted like the places row's route
// when direct, dashed amber when relayed, faint while connecting. You are
// the accent window. Static: the drawing never animates. The picture is
// `aria-hidden`; the same facts, with how each node is reached, are a list
// for assistive technology.

import { useI18n } from "../../../../i18n/I18nProvider";
import type { DecorSlotProps } from "../../../theme/decorSlots";
import {
  layoutLinkMap,
  type LinkMapFrame,
  type PlacedLinkNode,
} from "../../../theme/linkMapLayout";
import { linkLabel, linkMapFacts } from "../../../theme/linkMapModel";
import { HubVisuallyHidden } from "../../../ui/primitive/HubVisuallyHidden";

/** The drawing's coordinate box (the SVG scales to its column) and how its labels use it. */
export const LINK_MAP_FRAME: LinkMapFrame = {
  box: { w: 264, h: 220 },
  nodeR: 8,
  selfR: 11,
  labelGap: 5,
  labelH: 11,
  labelChars: 8,
  selfChars: 12,
  charW: 6,
};
const { box: BOX, nodeR: NODE_R, selfR: SELF_R } = LINK_MAP_FRAME;
const { labelChars: LABEL_CHARS, selfChars: SELF_CHARS } = LINK_MAP_FRAME;

function point(placed: readonly PlacedLinkNode[], id: string): { x: number; y: number } | null {
  const found = placed.find((node) => node.id === id);
  return found === undefined ? null : { x: found.x, y: found.y };
}

/** A flight arc from `a` to `b`, bowed upwards like a route on a map. */
function arc(a: { x: number; y: number }, b: { x: number; y: number }): string {
  const mx = (a.x + b.x) / 2;
  const my = (a.y + b.y) / 2 - Math.hypot(b.x - a.x, b.y - a.y) * 0.18;
  const f = (value: number) => Math.round(value * 10) / 10;
  return `M${f(a.x)} ${f(a.y)} Q${f(mx)} ${f(my)} ${f(b.x)} ${f(b.y)}`;
}

export function LinkMap({ nodes, edges, focusId, layout = "centre" }: DecorSlotProps["LinkMap"]) {
  const { messages } = useI18n();
  const text = messages.shell.linkMap;
  const words = {
    direct: text.pathDirect,
    relayed: text.pathRelayed,
    connecting: text.pathConnecting,
    online: text.pathOnline,
    device: text.yourDevice,
    state: messages.dock.deviceState,
  };
  const placed = layoutLinkMap(nodes, LINK_MAP_FRAME, layout).nodes;
  return (
    <figure data-scope="link-map" data-part="root"
      className="hub-has-scope hub-scope-link-map hub-has-part hub-part-root"
    >
      <svg data-scope="link-map" data-part="drawing" viewBox={`0 0 ${BOX.w} ${BOX.h}`} aria-hidden="true" focusable="false"
        className="hub-has-scope hub-scope-link-map hub-has-part hub-part-drawing"
      >
        <rect data-scope="link-map" data-part="card" x="0" y="0" width={BOX.w} height={BOX.h} rx="14"
          className="hub-has-scope hub-scope-link-map hub-has-part hub-part-card"
        />
        {edges.map((edge) => {
          const from = point(placed, edge.from);
          const to = point(placed, edge.to);
          if (from === null || to === null) return null;
          return (
            <path
              key={`${edge.from}-${edge.to}`}
              data-scope="link-map"
              data-part="edge"
              data-path={edge.path ?? "unknown"}
              d={arc(from, to)}
              className="hub-has-scope hub-scope-link-map hub-has-part hub-part-edge"
            />
          );
        })}
        {placed.map((node) => {
          const self = node.kind !== "more" && node.node.kind === "self";
          const r = self ? SELF_R : NODE_R;
          return (
            <g
              key={node.id}
              data-scope="link-map"
              data-part="node"
              data-kind={node.kind === "more" ? "more" : node.node.kind}
              data-path={node.kind === "more" ? undefined : node.node.path}
              data-state={node.kind === "more" ? undefined : node.node.state}
              data-focused={node.id === focusId ? "" : undefined}
              className="hub-has-scope hub-scope-link-map hub-has-part hub-part-node"
            >
              <circle data-part="window" cx={node.x} cy={node.y} r={r}
                className="hub-has-part hub-part-window"
              />
              {/* The dot sits in the ring's centre (owner, 2026-10-05: an offset read as a fault). */}
              <circle data-part="crown" cx={node.x} cy={node.y} r={r * 0.45}
                className="hub-has-part hub-part-crown"
              />
              {node.kind !== "more" && node.node.kind === "server" && (
                <rect x={node.x - r - 3} y={node.y - r - 3} width={(r + 3) * 2} height={(r + 3) * 2}
                  transform={`rotate(45 ${node.x} ${node.y})`} data-part="server"
                  className="hub-has-part hub-part-server"
                />
              )}
              <text
                x={node.x}
                y={node.y + r + 12}
                textAnchor="middle"
                data-type="micro"
                data-user-text={node.kind === "more" ? undefined : ""}
              >
                {node.kind === "more"
                  ? `+${node.count}`
                  : linkLabel(node.node, node.node.kind === "self" ? SELF_CHARS : LABEL_CHARS)}
              </text>
            </g>
          );
        })}
      </svg>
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
