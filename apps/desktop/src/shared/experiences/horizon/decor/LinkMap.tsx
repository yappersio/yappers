// Horizon's link map (design-system 2.7, 4.4; the mesh of the mockup's sync
// card grown to a column): the shared layout (`layoutLinkMap`) drawn as the
// mesh draws it. You are the atmosphere hub, everyone else a small glass
// node; direct links are atmosphere lines, relayed ones dashed amber,
// connecting ones faint and dotted. A live link (a voice link in the
// connected state) carries a light toward you on the compositor, under the
// ambient policy (`decor`); a speaking node wears the voice green. The
// picture is `aria-hidden`; the same facts, with how each node is reached,
// are a list for assistive technology.

import { useRef } from "react";

import { useI18n } from "../../../../i18n/I18nProvider";
import type { DecorSlotProps } from "../../../theme/decorSlots";
import {
  layoutLinkMap,
  type LinkMapFrame,
  type PlacedLinkNode,
} from "../../../theme/linkMapLayout";
import { linkLabel, linkMapFacts } from "../../../theme/linkMapModel";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubVisuallyHidden } from "../../../ui/primitive/HubVisuallyHidden";

/** The drawing's box in CSS px (the SVG keeps it, the column is wider), and its labels' room. */
export const LINK_MAP_FRAME: LinkMapFrame = {
  box: { w: 264, h: 220 },
  nodeR: 7,
  selfR: 10,
  labelGap: 5,
  labelH: 11,
  labelChars: 8,
  selfChars: 4,
  charW: 6.3,
};
const { box: BOX, nodeR: NODE_R, selfR: SELF_R, labelChars: LABEL_CHARS } = LINK_MAP_FRAME;

const f1 = (value: number) => Math.round(value * 10) / 10;

function point(placed: readonly PlacedLinkNode[], id: string): { x: number; y: number } | null {
  const found = placed.find((node) => node.id === id);
  return found === undefined ? null : { x: found.x, y: found.y };
}

interface Light {
  key: string;
  from: { x: number; y: number };
  to: { x: number; y: number };
  path: string;
}

function Lights({ lights }: { lights: readonly Light[] }) {
  const layer = useRef<HTMLSpanElement>(null);
  useAmbientLoop("decor", layer, (element) =>
    [...element.querySelectorAll<HTMLElement>('[data-part="light"]')].map((dot, index) => {
      const light = lights[index];
      const dx = light === undefined ? 0 : light.to.x - light.from.x;
      const dy = light === undefined ? 0 : light.to.y - light.from.y;
      return dot.animate(
        [
          { offset: 0, transform: "translate(0px, 0px)", opacity: 0 },
          { offset: 1 / 3, opacity: 1 },
          { offset: 2 / 3, opacity: 1 },
          { offset: 1, transform: `translate(${f1(dx)}px, ${f1(dy)}px)`, opacity: 0 },
        ],
        { duration: 2_200 + (index % 3) * 700, delay: index * 450, iterations: Infinity, easing: "linear" },
      );
    }),
  );
  return (
    <span ref={layer} data-scope="link-map" data-part="lights" aria-hidden="true"
      className="hub-has-scope hub-scope-link-map hub-has-part hub-part-lights"
    >
      {lights.map((light) => (
        <span
          key={light.key}
          data-part="light"
          data-path={light.path}
          style={{ left: `${f1(light.from.x)}px`, top: `${f1(light.from.y)}px` }}
          className="hub-has-part hub-part-light"
        />
      ))}
    </span>
  );
}

export function LinkMap({ nodes, edges, focusId, layout = "centre" }: DecorSlotProps["LinkMap"]) {
  const { messages } = useI18n();
  const text = messages.experienceHorizon.linkMap;
  const words = {
    direct: text.pathDirect,
    relayed: text.pathRelayed,
    connecting: text.pathConnecting,
    online: text.pathOnline,
    device: text.yourDevice,
    state: messages.dock.deviceState,
  };
  const placed = layoutLinkMap(nodes, LINK_MAP_FRAME, layout).nodes;
  const self = nodes.find((node) => node.kind === "self") ?? null;
  const lights: Light[] = [];
  for (const edge of edges) {
    if (!edge.live) continue;
    const from = point(placed, edge.to === self?.id ? edge.from : edge.to);
    const to = point(placed, edge.to === self?.id ? edge.to : edge.from);
    if (from !== null && to !== null) lights.push({ key: `${edge.from}-${edge.to}`, from, to, path: edge.path ?? "unknown" });
  }
  return (
    <figure data-scope="link-map" data-part="root"
      className="hub-has-scope hub-scope-link-map hub-has-part hub-part-root"
    >
      <span data-scope="link-map" data-part="stage" aria-hidden="true"
        className="hub-has-scope hub-scope-link-map hub-has-part hub-part-stage"
      >
        <svg data-scope="link-map" data-part="drawing" viewBox={`0 0 ${BOX.w} ${BOX.h}`} focusable="false"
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
                d={`M${f1(from.x)} ${f1(from.y)} L${f1(to.x)} ${f1(to.y)}`}
                className="hub-has-scope hub-scope-link-map hub-has-part hub-part-edge"
              />
            );
          })}
          {placed.map((node) => {
            const isSelf = node.kind !== "more" && node.node.kind === "self";
            const r = isSelf ? SELF_R : NODE_R;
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
                {isSelf && <circle data-part="glow" cx={node.x} cy={node.y} r={r * 1.7}
                  className="hub-has-part hub-part-glow"
                />}
                <circle data-part="disc" cx={node.x} cy={node.y} r={r}
                  className="hub-has-part hub-part-disc"
                />
                {node.kind !== "more" && node.node.kind === "server" && (
                  <rect x={node.x - r - 3} y={node.y - r - 3} width={(r + 3) * 2} height={(r + 3) * 2}
                    transform={`rotate(45 ${node.x} ${node.y})`} data-part="server"
                    className="hub-has-part hub-part-server"
                  />
                )}
                {isSelf && <circle data-part="core" cx={node.x} cy={node.y} r={r * 0.4}
                  className="hub-has-part hub-part-core"
                />}
                <text
                  x={node.x}
                  y={node.y + r + 12}
                  textAnchor="middle"
                  data-user-text={node.kind === "more" ? undefined : ""}
                >
                  {node.kind === "more"
                    ? text.more(node.count)
                    : isSelf
                      ? text.you
                      : linkLabel(node.node, LABEL_CHARS)}
                </text>
              </g>
            );
          })}
        </svg>
        {lights.length > 0 && <Lights key={lights.map((light) => light.key).join("|")} lights={lights} />}
      </span>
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
