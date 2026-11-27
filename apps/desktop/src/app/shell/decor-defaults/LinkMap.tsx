// Default link map (design-system 2.7): the shared deterministic layout
// (`layoutLinkMap`) drawn as a plain static diagram -- straight edges, dots
// coloured by link path or device state, labels under the dots. Nothing
// moves: only a pack's style may pulse, and only along live voice edges.
// The picture is `aria-hidden`; the same facts, each node's full name and
// how it is reached, are a list for assistive technology.

import { useI18n } from "../../../i18n/I18nProvider";
import type { DecorSlotProps } from "../../../shared/theme/decorSlots";
import {
  layoutLinkMap,
  type LinkMapFrame,
  type PlacedLinkNode,
} from "../../../shared/theme/linkMapLayout";
import { linkLabel, linkMapFacts } from "../../../shared/theme/linkMapModel";
import { HubVisuallyHidden } from "../../../shared/ui/primitive/HubVisuallyHidden";

/** The drawing's coordinate box (the SVG scales to its column) and how its labels use it. */
export const LINK_MAP_FRAME: LinkMapFrame = {
  box: { w: 264, h: 220 },
  nodeR: 7,
  selfR: 10,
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

/**
 * A node's name on a plate of the map's ground, so the edges that leave a centred node never run
 * through its name ("This device", test 0.0.1 #5). The plate is sized from the label's columns.
 */
function NodeLabel({ x, y, text }: { x: number; y: number; text: string }) {
  const width = [...text].length * LINK_MAP_FRAME.charW + 6;
  return (
    <>
      <rect data-scope="link-map" data-part="label-ground" x={x - width / 2} y={y - 9} width={width}
        height={LINK_MAP_FRAME.labelH + 2}
        className="hub-has-scope hub-scope-link-map hub-has-part hub-part-label-ground" />
      <text x={x} y={y} textAnchor="middle" data-type="micro" data-user-text="">{text}</text>
    </>
  );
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
      <svg
        data-scope="link-map"
        data-part="drawing"
        viewBox={`0 0 ${BOX.w} ${BOX.h}`}
        aria-hidden="true"
        focusable="false"
        className="hub-has-scope hub-scope-link-map hub-has-part hub-part-drawing"
      >
        {edges.map((edge) => {
          const from = point(placed, edge.from);
          const to = point(placed, edge.to);
          if (from === null || to === null) return null;
          return (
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
          );
        })}
        {placed.map((node) =>
          node.kind === "more" ? (
            <g key={node.id} data-scope="link-map" data-part="node" data-kind="more"
              className="hub-has-scope hub-scope-link-map hub-has-part hub-part-node"
            >
              <circle cx={node.x} cy={node.y} r={NODE_R} />
              <text x={node.x} y={node.y + NODE_R + 12} textAnchor="middle" data-type="micro">
                {`+${node.count}`}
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
              className="hub-has-scope hub-scope-link-map hub-has-part hub-part-node"
            >
              <circle cx={node.x} cy={node.y} r={node.node.kind === "self" ? SELF_R : NODE_R} />
              {node.node.kind === "server" && (
                <rect x={node.x - NODE_R - 3} y={node.y - NODE_R - 3}
                  width={(NODE_R + 3) * 2} height={(NODE_R + 3) * 2}
                  transform={`rotate(45 ${node.x} ${node.y})`} data-part="server"
                  className="hub-has-scope hub-scope-link-map hub-has-part hub-part-server"
                />
              )}
              <NodeLabel x={node.x} y={node.y + (node.node.kind === "self" ? SELF_R : NODE_R) + 12}
                text={linkLabel(node.node, node.node.kind === "self" ? SELF_CHARS : LABEL_CHARS)} />
            </g>
          ),
        )}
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
