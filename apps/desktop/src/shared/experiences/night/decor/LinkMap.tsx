// Night Transit link map (design-system 4.2 "Link map"; the mockup's
// `.netmap`): a small metro map. You are the terminus on the left ("You");
// the people are stations on up to three lines branching from you, two to a
// line: direct paths in the Space's line colour, a relayed path dashed in
// the caution colour through a diamond relay node, a connecting path dotted
// grey, a link with no known path (a device) a plain neutral line. When
// more people ride than the lines hold, the last station is a "+N" station
// for the rest; nobody is dropped. Station signs are first names; no
// latency figure exists, so none is drawn. Pulses (small lights
// running out along a line to its live station) ride only on lines whose
// voice link is connected, as transform keyframes sampled along the line,
// under the ambient policy; on Home and Devices nothing moves. The picture
// is `aria-hidden`; everyone and their path are a list for assistive
// technology.

import { useLayoutEffect, useRef, type RefObject } from "react";
import { useStore } from "zustand";

import { useI18n } from "../../../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { DecorSlotProps, LinkNode, LinkPath } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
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

export type Station = { kind: "person"; node: LinkNode; x: number } | { kind: "more"; count: number; x: number };

/** A line's path; "unknown" for links that report none (devices). */
export type LanePath = LinkPath | "unknown";

export interface Lane {
  index: number;
  path: LanePath;
  /** The x of the farthest station on a connected voice link, where the line's pulse stops. */
  liveX: number | null;
  stations: Station[];
}

/** A station sign carries the first name (the full name is in the list for assistive technology). */
function stationName(label: string): string {
  return label.trim().split(/\s+/)[0] ?? label;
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
 * no known path, relayed last; two stations to a line (a relayed one alone,
 * past its relay). When people are left over, the last station becomes "+N"
 * for it and the rest.
 */
export function planLanes(
  nodes: readonly LinkNode[],
  edges: DecorSlotProps["LinkMap"]["edges"],
  selfId: string | null,
): Lane[] {
  const edgeOf = (id: string) =>
    edges.find((edge) => (edge.from === selfId && edge.to === id) || (edge.to === selfId && edge.from === id));
  const pathFor = (node: LinkNode): LanePath => edgeOf(node.id)?.path ?? node.path ?? "unknown";
  const people = nodes.filter((node) => node.id !== selfId);
  const order: LanePath[] = ["direct", "connecting", "unknown", "relayed"];
  const lanes: Omit<Lane, "liveX">[] = [];
  let placed = 0;
  for (const path of order) {
    const group = people.filter((node) => pathFor(node) === path);
    const perLane = path === "relayed" ? 1 : 2;
    for (let start = 0; start < group.length && lanes.length < LANES.length; start += perLane) {
      const members = group.slice(start, start + perLane);
      const xs = path === "relayed" ? [196] : members.length === 1 ? [160] : [128, 196];
      lanes.push({
        index: lanes.length,
        path,
        stations: members.map((node, index): Station => ({ kind: "person", node, x: xs[index] })),
      });
      placed += members.length;
    }
  }
  const left = people.length - placed;
  if (left > 0 && lanes.length > 0) {
    const last = lanes[lanes.length - 1];
    const end = last.stations[last.stations.length - 1];
    last.stations[last.stations.length - 1] = { kind: "more", count: left + 1, x: end.x };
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

export function LinkMap({ nodes, edges, focusId }: DecorSlotProps["LinkMap"]) {
  const { messages } = useI18n();
  const text = messages.experienceNight.linkMap;
  const self = nodes.find((node) => node.kind === "self") ?? null;
  const lanes = planLanes(nodes, edges, self?.id ?? null);
  const pulses = useRef<HTMLDivElement>(null);
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const live = lanes.filter((lane) => lane.liveX !== null && !reduced);
  usePulses(pulses, lanes, live.map((lane) => `${lane.index}:${lane.liveX}`).join(","));
  const personLine = (label: string, path: LinkPath | null) =>
    path === null ? label : text.person(label, text.path[path]);
  const pathOfNode = (node: LinkNode): LinkPath | null =>
    edges.find((edge) => edge.to === node.id || edge.from === node.id)?.path ?? node.path ?? null;

  return (
    <figure data-scope="link-map" data-part="root" data-map="night">
      <svg data-scope="link-map" data-part="drawing" viewBox="0 0 240 168" aria-hidden="true" focusable="false">
        {lanes.map((lane) => {
          const d = pathOf(LANES[lane.index]);
          return (
            <g key={`lane-${lane.index}`} data-scope="link-map" data-part="line" data-path={lane.path}>
              <path data-part="line-glow" d={d} />
              <path data-part="line-rail" d={d} />
            </g>
          );
        })}
        {lanes
          .filter((lane) => lane.path === "relayed")
          .map((lane) => (
            <g key={`relay-${lane.index}`} data-scope="link-map" data-part="relay">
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
              <g key={`more-${lane.index}`} data-scope="link-map" data-part="node" data-kind="more" data-path={lane.path}>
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
                data-focused={station.node.id === focusId ? "" : undefined}
              >
                <circle cx={station.x} cy={LANE_Y[lane.index]} r="6" />
                <text
                  x={station.x}
                  y={LANE_Y[lane.index] - 12}
                  textAnchor="middle"
                  lang={userTextLang(station.node.label)}
                >
                  {stationName(station.node.label)}
                </text>
              </g>
            ),
          ),
        )}
        {self !== null && (
          <g data-scope="link-map" data-part="node" data-kind="self">
            <circle data-part="self-ring" cx={SELF[0]} cy={SELF[1]} r="9" />
            <circle data-part="self-core" cx={SELF[0]} cy={SELF[1]} r="3.5" />
            <text x={SELF[0]} y={SELF[1] + 28} textAnchor="middle">
              {text.you}
            </text>
          </g>
        )}
      </svg>
      <div ref={pulses} data-scope="link-map" data-part="pulses" aria-hidden="true">
        {live.map((lane) => (
          <i
            key={`pulse-${lane.index}`}
            data-scope="link-map"
            data-part="pulse"
            data-lane={lane.index}
            data-path={lane.path}
          />
        ))}
      </div>
      <HubVisuallyHidden as="ul">
        {nodes.map((node) => (
          <li key={node.id} lang={userTextLang(node.label)}>
            {node.kind === "self" ? node.label : personLine(node.label, pathOfNode(node))}
          </li>
        ))}
      </HubVisuallyHidden>
    </figure>
  );
}
