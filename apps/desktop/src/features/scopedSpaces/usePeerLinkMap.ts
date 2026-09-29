// The Peers map a Space's panel draws (`peerLinkMap`), held steady. Presence
// flaps while a network restarts or a peer's announcement is a moment late,
// and a ring that loses a node and gets it back reflows every other node
// twice. So a peer that leaves the source stays where it is, dimmed and with
// no line, for `PEER_MAP_HOLD_MS` (the very delay the panel's "Waiting for
// peers" note waits, `usePeersPending`), and goes only if it has not come
// back by then. A peer that comes (or comes back) is drawn at once; a link
// that goes is not held: its line goes at once.

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import type { LinkEdge, LinkNode } from "../../shared/theme/decorSlots";

import type { MemberView } from "./memberSections";
import { peerLinkMap, type PeerLinkMapLabels } from "./peerLinkMap";
import { PEERS_PENDING_DELAY_MS } from "./usePeersPending";

/** How long a peer that left stays on the map. */
export const PEER_MAP_HOLD_MS = PEERS_PENDING_DELAY_MS;

/** The peers that left the source, kept in place until they come back or the hold runs out. */
export interface DepartureHold {
  /**
   * Reports the source's nodes now and returns the nodes to draw: the source's
   * (in its order) with each peer that left still in the place it had, dimmed
   * (`state: "inactive"`) and with no path.
   */
  observe(nodes: readonly LinkNode[]): LinkNode[];
  /** Cancels every hold and forgets what was drawn. */
  dispose(): void;
}

/**
 * `onRelease` runs when a hold ran out (a timer, never a poll); the caller
 * then observes its latest nodes again.
 */
export function createDepartureHold(holdMs: number, onRelease: () => void): DepartureHold {
  let drawn: LinkNode[] = [];
  const held = new Map<string, { node: LinkNode; timer: ReturnType<typeof setTimeout> }>();
  return {
    observe(nodes) {
      const present = new Set(nodes.map((node) => node.id));
      for (const [id, entry] of held) {
        if (!present.has(id)) continue;
        clearTimeout(entry.timer);
        held.delete(id);
      }
      for (const node of drawn) {
        if (node.kind !== "peer" || present.has(node.id) || held.has(node.id)) continue;
        held.set(node.id, {
          node: { id: node.id, kind: node.kind, label: node.label, state: "inactive" },
          timer: setTimeout(() => {
            held.delete(node.id);
            drawn = drawn.filter((candidate) => candidate.id !== node.id);
            onRelease();
          }, holdMs),
        });
      }
      const next = [...nodes];
      // A held peer goes back right after the node that came before it, if that one is drawn.
      drawn.forEach((node, index) => {
        const entry = held.get(node.id);
        if (entry === undefined) return;
        let after = -1;
        for (let before = index - 1; before >= 0 && after === -1; before -= 1) {
          after = next.findIndex((candidate) => candidate.id === drawn[before].id);
        }
        next.splice(after + 1, 0, entry.node);
      });
      drawn = next;
      return next;
    },
    dispose() {
      for (const entry of held.values()) clearTimeout(entry.timer);
      held.clear();
      drawn = [];
    },
  };
}

function sameNodes(a: readonly LinkNode[], b: readonly LinkNode[]): boolean {
  return (
    a.length === b.length &&
    a.every((node, index) => {
      const other = b[index];
      return (
        node.id === other.id &&
        node.kind === other.kind &&
        node.label === other.label &&
        node.path === other.path &&
        node.state === other.state &&
        node.speaking === other.speaking &&
        node.detail === other.detail
      );
    })
  );
}

function sameEdges(a: readonly LinkEdge[], b: readonly LinkEdge[]): boolean {
  return (
    a.length === b.length &&
    a.every((edge, index) => {
      const other = b[index];
      const same = edge.from === other.from && edge.to === other.to;
      return same && edge.path === other.path && edge.live === other.live;
    })
  );
}

/**
 * A Space's Peers map from the views its panel shows, steady against flicker: presence answers
 * every second or so, and an answer that changes nothing on the map hands the map the very same
 * nodes and edges, so it does not draw again.
 */
export function usePeerLinkMap(
  views: readonly MemberView[],
  labels: PeerLinkMapLabels,
): { nodes: LinkNode[]; edges: LinkEdge[] } {
  const { you, rtt } = labels;
  const source = useMemo(() => peerLinkMap(views, { you, rtt }), [views, you, rtt]);
  const edges = useRef(source.edges);
  if (!sameEdges(edges.current, source.edges)) edges.current = source.edges;
  const [drawn, setDrawn] = useState(source.nodes);
  const latest = useRef(source.nodes);
  const [hold] = useState(() => {
    const created: DepartureHold = createDepartureHold(PEER_MAP_HOLD_MS, () =>
      setDrawn(created.observe(latest.current)),
    );
    return created;
  });
  // A layout effect, so the frame a peer leaves in never paints without it.
  useLayoutEffect(() => {
    latest.current = source.nodes;
    const next = hold.observe(source.nodes);
    setDrawn((current) => (sameNodes(current, next) ? current : next));
  }, [hold, source.nodes]);
  useEffect(() => hold.dispose, [hold]);
  return useMemo(() => ({ nodes: drawn, edges: edges.current }), [drawn, edges.current]);
}
