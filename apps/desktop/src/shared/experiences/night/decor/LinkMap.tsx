import { anatomyProps } from "../../../ui/anatomy";
// Night Transit link map (design-system 4.2 "Link map"; the mockup's
// `.netmap`): a small metro map. You are the terminus on the left ("You");
// the people are stations on up to three lines branching from you, two to a
// line: direct paths in the Space's line colour, a relayed path dashed in
// the caution colour through a diamond relay node, a connecting path dotted
// grey, a link with no known path (a device) a plain neutral line, and a
// person who is here without a link to this device on a faint dashed line of
// their own. When more people ride than the lines hold, the last station is
// a "+N" station for the rest; nobody is dropped. Station signs are first
// names, cut with an ellipsis (the full names are in the list); no latency
// figure is drawn (the list says it). Pulses (small lights running out along
// a line to its live station) ride only on lines whose voice link is
// connected, as transform keyframes sampled along the line, under the
// ambient policy; on Home and Devices nothing moves. The picture is
// `aria-hidden`; everyone and how they are reached are a list for assistive
// technology.

import { useLayoutEffect, useRef, type RefObject } from "react";
import { useStore } from "zustand";

import { useI18n } from "../../../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { DecorSlotProps, LinkNode, LinkPath } from "../../../theme/decorSlots";
import {
  linkLabel,
  linkMapFacts,
  nodePath,
  truncateLinkLabel,
} from "../../../theme/linkMapModel";
import { layoutLinkMap, type LinkMapFrame } from "../../../theme/linkMapLayout";
import { ambientMode, registerAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubVisuallyHidden } from "../../../ui/primitive/HubVisuallyHidden";
import { pulseAnimation } from "../portal/layers";

type Point = readonly [number, number];

/** The mockup's three lines out of the terminus at (22, 84). */
const LANES: readonly (readonly Point[])[] = [
  [
    [22, 84],
    [44, 84],
    [92, 36],
    [226, 36],
  ],
  [
    [22, 84],
    [226, 84],
  ],
  [
    [22, 84],
    [44, 84],
    [92, 132],
    [226, 132],
  ],
];
const LANE_Y = [36, 84, 132] as const;
const SELF: Point = [22, 84];
const RELAY_X = 128;
/** A station sign takes at most this many columns (the stations stand 68 apart). */
const SIGN_CHARS = 9;

export type Station =
  | { kind: "person"; node: LinkNode; x: number }
  | { kind: "more"; count: number; x: number };

/**
 * A line's path: the link it draws, "unknown" for links that report none (devices) and
 * "none" for people who are here without a link to this device.
 */
export type LanePath = LinkPath | "unknown" | "none";

export interface Lane {
  index: number;
  path: LanePath;
  /** The x of the farthest station on a connected voice link, where the line's pulse stops. */
  liveX: number | null;
  stations: Station[];
}

/** A station sign: a person's first name, a device from the middle (its tail tells it apart). */
export function stationSign(node: LinkNode): string {
  if (node.kind === "device") return linkLabel(node, SIGN_CHARS);
  const first = node.label.trim().split(/\s+/)[0] ?? node.label;
  return truncateLinkLabel(first, SIGN_CHARS);
}

function pathOf(points: readonly Point[]): string {
  return points.map(([x, y], index) => `${index === 0 ? "M" : "L"}${x} ${y}`).join(" ");
}

/** A lane's points up to x (the pulse's run to the live station). */
function pointsTo(points: readonly Point[], x: number): Point[] {
  const kept: Point[] = [];
  for (const point of points) {
    if (point[0] >= x) {
      kept.push([x, point[1]]);
      return kept;
    }
    kept.push(point);
  }
  return kept;
}

/**
 * People onto lines (pure): direct first, then connecting, then those with
 * no known path, relayed next, and last those who are here without a link;
 * two stations to a line (a relayed one alone, past its relay). A relayed
 * person keeps a line while any exists, however many are direct. When people
 * are left over, "+N" stands for them: on the free place of a line with one
 * station, else in place of the last station of the last unrelayed line.
 */
export function planLanes(
  nodes: readonly LinkNode[],
  edges: DecorSlotProps["LinkMap"]["edges"],
  selfId: string | null,
): Lane[] {
  const edgeOf = (id: string) =>
    edges.find((edge) => (edge.from === selfId && edge.to === id) || (edge.to === selfId && edge.from === id));
  const pathFor = (node: LinkNode): LanePath =>
    nodePath(node, edges) ?? (node.kind === "peer" ? "none" : "unknown");
  const people = nodes.filter((node) => node.id !== selfId);
  const lanes: Omit<Lane, "liveX">[] = [];
  let placed = 0;
  const fill = (path: LanePath, limit: number) => {
    const group = people.filter((node) => pathFor(node) === path);
    const perLane = path === "relayed" ? 1 : 2;
    for (let start = 0; start < group.length && lanes.length < limit; start += perLane) {
      const members = group.slice(start, start + perLane);
      const xs = path === "relayed" ? [196] : members.length === 1 ? [160] : [128, 196];
      lanes.push({
        index: lanes.length,
        path,
        stations: members.map((node, index): Station => ({ kind: "person", node, x: xs[index] })),
      });
      placed += members.length;
    }
  };
  const open = LANES.length - (people.some((node) => pathFor(node) === "relayed") ? 1 : 0);
  for (const path of ["direct", "connecting", "unknown"] as const) fill(path, open);
  fill("relayed", LANES.length);
  fill("none", LANES.length);
  const left = people.length - placed;
  if (left > 0 && lanes.length > 0) {
    const room = lanes.find((lane) => lane.path !== "relayed" && lane.stations.length === 1);
    if (room !== undefined) {
      room.stations = [{ ...room.stations[0], x: 128 }, { kind: "more", count: left, x: 196 }];
    } else {
      const unrelayed = [...lanes].reverse().find((lane) => lane.path !== "relayed");
      const last = unrelayed ?? lanes[lanes.length - 1];
      const end = last.stations[last.stations.length - 1];
      last.stations[last.stations.length - 1] = { kind: "more", count: left + 1, x: end.x };
    }
  }
  // The relayed lines take the bottom slot; one line alone runs straight.
  const slots = [...lanes.filter((lane) => lane.path !== "relayed"), ...lanes.filter((lane) => lane.path === "relayed")];
  const positions = slots.length === 1 ? [1] : slots.length === 2 ? [0, 1] : [0, 1, 2];
  return slots.map((lane, index) => {
    const live = lane.stations.filter((station) => station.kind === "person" && edgeOf(station.node.id)?.live === true);
    return {
      ...lane,
      index: lane.path === "relayed" && slots.length < 3 ? 2 : positions[index],
      liveX: live.length === 0 ? null : Math.max(...live.map((station) => station.x)),
    };
  });
}

/** Runs the pulses of the live lines under the ambient policy (decor loops, paused unfocused, idle and in portals). */
function usePulses(container: RefObject<HTMLDivElement | null>, lanes: readonly Lane[], signature: string): void {
  const ambient = useStore(appliedAppearanceStore, (state) => state.effective.ambient);
  const reducedMotion = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const mode = ambientMode("decor", { ambient, reducedMotion });
  const current = useRef(lanes);
  current.current = lanes;
  useLayoutEffect(() => {
    const element = container.current;
    if (element === null || mode !== "run") return undefined;
    const animations: Animation[] = [];
    element.querySelectorAll<HTMLElement>('[data-part="pulse"]').forEach((pulse, order) => {
      const lane = current.current.find((candidate) => String(candidate.index) === pulse.dataset.lane);
      if (lane === undefined || lane.liveX === null) return;
      animations.push(pulseAnimation(pulse, pointsTo(LANES[lane.index], lane.liveX), order));
    });
    const unregister = registerAmbientLoop({
      setPaused(paused) {
        for (const animation of animations) {
          if (paused) animation.pause();
          else animation.play();
        }
      },
    });
    return () => {
      unregister();
      for (const animation of animations) animation.cancel();
    };
  }, [container, mode, signature]);
}

export function LinkMap(props: DecorSlotProps["LinkMap"]) {
  return props.layout === "centre" ? <CentreLinkMap {...props} /> : <TransitLinkMap {...props} />;
}

export const LINK_MAP_FRAME: LinkMapFrame = {
  box: { w: 240, h: 168 }, nodeR: 6, selfR: 9, labelGap: 4, labelH: 12,
  labelChars: 9, selfChars: 5, charW: 6,
};

/** Static metro rails around a central local device; voice keeps its original transit lanes. */
function CentreLinkMap({ nodes, edges, focusId }: DecorSlotProps["LinkMap"]) {
  const { messages } = useI18n();
  const text = messages.experienceNight.linkMap;
  const placed = layoutLinkMap(nodes, LINK_MAP_FRAME, "centre").nodes;
  const byId = new Map(placed.filter((node) => node.kind === "node").map((node) => [node.id, node]));
  const words = { direct: text.pathDirect, relayed: text.pathRelayed, connecting: text.pathConnecting,
    online: text.pathOnline, device: text.yourDevice, state: messages.dock.deviceState };
  return <figure data-scope="link-map" data-part="root" data-map="night" data-layout="centre" className="hub-has-scope hub-scope-link-map hub-has-part hub-part-root">
    <svg data-scope="link-map" data-part="drawing" viewBox="0 0 240 168" aria-hidden="true" focusable="false" className="hub-has-scope hub-scope-link-map hub-has-part hub-part-drawing">
      {edges.map((edge, index) => {
        const from = byId.get(edge.from), to = byId.get(edge.to);
        if (from === undefined || to === undefined) return null;
        const x = (from.x + to.x) / 2, y = (from.y + to.y) / 2;
        const d = "M" + from.x + " " + from.y + " H" + x + " V" + to.y + " H" + to.x;
        return <g key={index} data-scope="link-map" data-part="line" data-path={edge.path ?? "unknown"} className="hub-has-scope hub-scope-link-map hub-has-part hub-part-line">
          <path data-part="line-glow" d={d} className="hub-has-part hub-part-line-glow" /><path data-part="line-rail" d={d} className="hub-has-part hub-part-line-rail" />
          {edge.path === "relayed" && <g data-scope="link-map" data-part="relay" className="hub-has-scope hub-scope-link-map hub-has-part hub-part-relay">
            <rect x={x - 5} y={y - 5} width="10" height="10" rx="2" transform={"rotate(45 " + x + " " + y + ")"} />
          </g>}
        </g>;
      })}
      {placed.map((at) => {
        if (at.kind === "more") return <g key="more" data-scope="link-map" data-part="node" data-kind="more" className="hub-has-scope hub-scope-link-map hub-has-part hub-part-node">
          <circle cx={at.x} cy={at.y} r="6" /><text x={at.x} y={at.y + 22} textAnchor="middle">+{at.count}</text>
        </g>;
        const self = at.node.kind === "self";
        return <g key={at.id} data-scope="link-map" data-part="node" data-kind={at.node.kind}
          data-path={nodePath(at.node, edges) ?? "unknown"} data-state={at.node.state}
          data-focused={at.id === focusId ? "" : undefined} className="hub-has-scope hub-scope-link-map hub-has-part hub-part-node">
          <circle {...anatomyProps("circle", {
"data-part": self ? "self-ring" : undefined,
"cx": at.x,
"cy": at.y,
"r": self ? 9 : 6
})} />
          {at.node.kind === "server" && (
            <rect x={at.x - 9} y={at.y - 9} width="18" height="18" rx="2"
              transform={`rotate(45 ${at.x} ${at.y})`} data-part="server"
              className="hub-has-part hub-part-server"
            />
          )}
          {self && <circle data-part="self-core" cx={at.x} cy={at.y} r="3.5" className="hub-has-part hub-part-self-core" />}
          <text x={at.x} y={at.y + (self ? 25 : 22)} textAnchor="middle" data-user-text="">
            {self ? text.you : stationSign(at.node)}
          </text>
        </g>;
      })}
    </svg>
    <HubVisuallyHidden as="ul">{linkMapFacts(nodes, edges, words).map((fact) =>
      <li key={fact.id}><span data-user-text="">{fact.label}</span>{fact.note !== "" && ", " + fact.note}</li>)}</HubVisuallyHidden>
  </figure>;
}

function TransitLinkMap({ nodes, edges, focusId }: DecorSlotProps["LinkMap"]) {
  const { messages } = useI18n();
  const text = messages.experienceNight.linkMap;
  const words = {
    direct: text.pathDirect,
    relayed: text.pathRelayed,
    connecting: text.pathConnecting,
    online: text.pathOnline,
    device: text.yourDevice,
    state: messages.dock.deviceState,
  };
  const self = nodes.find((node) => node.kind === "self") ?? null;
  const lanes = planLanes(nodes, edges, self?.id ?? null);
  const pulses = useRef<HTMLDivElement>(null);
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const live = lanes.filter((lane) => lane.liveX !== null && !reduced);
  usePulses(pulses, lanes, live.map((lane) => `${lane.index}:${lane.liveX}`).join(","));

  return (
    <figure data-scope="link-map" data-part="root" data-map="night" className="hub-has-scope hub-scope-link-map hub-has-part hub-part-root">
      <svg data-scope="link-map" data-part="drawing" viewBox="0 0 240 168" aria-hidden="true" focusable="false" className="hub-has-scope hub-scope-link-map hub-has-part hub-part-drawing">
        {lanes.map((lane) => {
          const d = pathOf(LANES[lane.index]);
          return (
            <g key={`lane-${lane.index}`} data-scope="link-map" data-part="line" data-path={lane.path} className="hub-has-scope hub-scope-link-map hub-has-part hub-part-line">
              <path data-part="line-glow" d={d} className="hub-has-part hub-part-line-glow" />
              <path data-part="line-rail" d={d} className="hub-has-part hub-part-line-rail" />
            </g>
          );
        })}
        {lanes
          .filter((lane) => lane.path === "relayed")
          .map((lane) => (
            <g key={`relay-${lane.index}`} data-scope="link-map" data-part="relay" className="hub-has-scope hub-scope-link-map hub-has-part hub-part-relay">
              <rect
                x={RELAY_X - 6}
                y={LANE_Y[lane.index] - 6}
                width="12"
                height="12"
                rx="2"
                transform={`rotate(45 ${RELAY_X} ${LANE_Y[lane.index]})`}
              />
            </g>
          ))}
        {lanes.flatMap((lane) =>
          lane.stations.map((station) =>
            station.kind === "more" ? (
              <g key={`more-${lane.index}`} data-scope="link-map" data-part="node" data-kind="more" data-path={lane.path} className="hub-has-scope hub-scope-link-map hub-has-part hub-part-node">
                <circle cx={station.x} cy={LANE_Y[lane.index]} r="6" />
                <text x={station.x} y={LANE_Y[lane.index] - 12} textAnchor="middle">
                  +{station.count}
                </text>
              </g>
            ) : (
              <g
                key={station.node.id}
                data-scope="link-map"
                data-part="node"
                data-kind={station.node.kind}
                data-path={lane.path}
                data-state={station.node.state}
                data-focused={station.node.id === focusId ? "" : undefined} className="hub-has-scope hub-scope-link-map hub-has-part hub-part-node"
              >
                <circle cx={station.x} cy={LANE_Y[lane.index]} r="6" />
                {station.node.kind === "server" && (
                  <rect x={station.x - 9} y={LANE_Y[lane.index] - 9} width="18" height="18" rx="2"
                    transform={`rotate(45 ${station.x} ${LANE_Y[lane.index]})`} data-part="server"
                    className="hub-has-part hub-part-server"
                  />
                )}
                <text
                  x={station.x}
                  y={LANE_Y[lane.index] - 12}
                  textAnchor="middle"
                  data-user-text=""
                >
                  {stationSign(station.node)}
                </text>
              </g>
            ),
          ),
        )}
        {self !== null && (
          <g data-scope="link-map" data-part="node" data-kind="self" data-state={self.state} className="hub-has-scope hub-scope-link-map hub-has-part hub-part-node">
            <circle data-part="self-ring" cx={SELF[0]} cy={SELF[1]} r="9" className="hub-has-part hub-part-self-ring" />
            <circle data-part="self-core" cx={SELF[0]} cy={SELF[1]} r="3.5" className="hub-has-part hub-part-self-core" />
            <text x={SELF[0]} y={SELF[1] + 28} textAnchor="middle">
              {text.you}
            </text>
          </g>
        )}
      </svg>
      <div ref={pulses} data-scope="link-map" data-part="pulses" aria-hidden="true" className="hub-has-scope hub-scope-link-map hub-has-part hub-part-pulses">
        {live.map((lane) => (
          <i
            key={`pulse-${lane.index}`}
            data-scope="link-map"
            data-part="pulse"
            data-lane={lane.index}
            data-path={lane.path} className="hub-has-scope hub-scope-link-map hub-has-part hub-part-pulse"
          />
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
