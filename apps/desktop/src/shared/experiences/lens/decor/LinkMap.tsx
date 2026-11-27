// Aperture's link map (design-system 2.7, 4.3 "Link map"): a constellation
// on the white sheet -- every node a small lens (metal ring, graphite glass
// with a highlight), joined by fine straight lines; a relayed path dashed
// amber, a connecting one faint. You are the larger lens with the red index
// dot under it. Nodes keep the shared layout (`layoutLinkMap`). Static: the
// drawing never animates. The picture is `aria-hidden`; the same facts, with
// how each node is reached, are a list for assistive technology.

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
  box: { w: 240, h: 200 },
  nodeR: 8,
  selfR: 11,
  labelGap: 5,
  labelH: 10,
  labelChars: 8,
  selfChars: 12,
  charW: 5,
};
const { box: BOX, nodeR: NODE_R, selfR: SELF_R } = LINK_MAP_FRAME;
const { labelChars: LABEL_CHARS, selfChars: SELF_CHARS } = LINK_MAP_FRAME;

function point(placed: readonly PlacedLinkNode[], id: string): { x: number; y: number } | null {
  const found = placed.find((node) => node.id === id);
  return found === undefined ? null : { x: found.x, y: found.y };
}

const r1 = (value: number) => Math.round(value * 10) / 10;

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
              d={`M${r1(from.x)} ${r1(from.y)}L${r1(to.x)} ${r1(to.y)}`}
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
              data-speaking={node.kind !== "more" && node.node.speaking === true ? "" : undefined}
              data-focused={node.id === focusId ? "" : undefined}
              className="hub-has-scope hub-scope-link-map hub-has-part hub-part-node"
            >
              <circle data-part="ring" cx={node.x} cy={node.y} r={r}
                className="hub-has-part hub-part-ring"
              />
              <circle data-part="glass" cx={node.x} cy={node.y} r={r - 1.5}
                className="hub-has-part hub-part-glass"
              />
              <ellipse data-part="highlight" cx={r1(node.x - r * 0.3)} cy={r1(node.y - r * 0.4)} rx={r1(r * 0.4)} ry={r1(r * 0.22)}
                className="hub-has-part hub-part-highlight"
              />
              {node.kind !== "more" && node.node.kind === "server" && (
                <rect x={node.x - r - 3} y={node.y - r - 3} width={(r + 3) * 2} height={(r + 3) * 2}
                  transform={`rotate(45 ${node.x} ${node.y})`} data-part="server"
                  className="hub-has-part hub-part-server"
                />
              )}
              {self && <circle data-part="index" cx={node.x} cy={node.y + r + 4} r="2"
                className="hub-has-part hub-part-index"
              />}
              <text
                x={node.x}
                y={node.y + r + (self ? 16 : 12)}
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
