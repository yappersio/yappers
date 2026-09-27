// Default link map (design-system 2.7): the shared deterministic layout
// (`layoutLinkMap`) drawn as a plain static diagram -- straight edges, dots
// coloured by link path or device state, labels under the dots. Nothing
// moves: only a pack's style may pulse, and only along live voice edges.
// The picture is `aria-hidden`; the same facts are a list for assistive
// technology, each node's full name in it.

import type { DecorSlotProps } from "../../../shared/theme/decorSlots";
import { layoutLinkMap, type PlacedLinkNode } from "../../../shared/theme/linkMapLayout";
import { userTextLang } from "../../../shared/theme/userTextLang";
import { HubVisuallyHidden } from "../../../shared/ui/primitive/HubVisuallyHidden";

/** The drawing's coordinate box; the SVG scales to its column. */
const BOX = { w: 264, h: 220 } as const;
const NODE_R = 7;
const SELF_R = 10;

function point(placed: readonly PlacedLinkNode[], id: string): { x: number; y: number } | null {
  const found = placed.find((node) => node.id === id);
  return found === undefined ? null : { x: found.x, y: found.y };
}

export function LinkMap({ nodes, edges, focusId, layout = "centre" }: DecorSlotProps["LinkMap"]) {
  const placed = layoutLinkMap(nodes, BOX, layout).nodes;
  return (
    <figure data-scope="link-map" data-part="root">
      <svg
        data-scope="link-map"
        data-part="drawing"
        viewBox={`0 0 ${BOX.w} ${BOX.h}`}
        aria-hidden="true"
        focusable="false"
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
            />
          );
        })}
        {placed.map((node) =>
          node.kind === "more" ? (
            <g key={node.id} data-scope="link-map" data-part="node" data-kind="more">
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
            >
              <circle cx={node.x} cy={node.y} r={node.node.kind === "self" ? SELF_R : NODE_R} />
              <text
                x={node.x}
                y={node.y + (node.node.kind === "self" ? SELF_R : NODE_R) + 12}
                textAnchor="middle"
                data-type="micro"
                lang={userTextLang(node.node.label)}
              >
                {node.node.label}
              </text>
            </g>
          ),
        )}
      </svg>
      <HubVisuallyHidden as="ul">
        {nodes.map((node) => (
          <li key={node.id} lang={userTextLang(node.label)}>
            {node.label}
          </li>
        ))}
      </HubVisuallyHidden>
    </figure>
  );
}
