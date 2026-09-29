// A Space's Peers map as data (Night Transit and Relay draw it beside the
// members): you, and every member the panel shows online, with the path of
// this device's live session where it holds one. It is made from the same
// `MemberView`s the panel's rows, its tally and its "Waiting for peers" note
// read (`memberViews`), so the map, the rows and the header's "N here" name
// the same people over the same paths: an online member without a session is
// a node without a line, never left out, and a member that is not online is
// not drawn. Pure: no React, store or bridge calls.
//
// Honesty (design-system Appendix B): presence reports one link per account
// (this device's newest live session with it), so a member with several
// devices is one node, drawn by that link. The reader's own row is never a
// node: the reader is "You", and the reader's other devices are that same
// account (one row in the panel). Nothing on this map pulses: only a voice
// link in the connected state carries traffic the app can prove.

import type { LinkEdge, LinkNode, LinkPath } from "../../shared/theme/decorSlots";

import type { MemberView } from "./memberSections";
import { voiceFirstName } from "./voiceStageModel";

/** The id of the reader's own node. */
export const PEER_MAP_SELF_NODE = "self";

export interface PeerLinkMapLabels {
  /** The reader's own node: "You". */
  you: string;
  /** The panel's words for a link's round trip (`spaceAdmin.rtt`). */
  rtt: (ms: number) => string;
}

/** The path of a view's live session, when it holds one and presence could tell it. */
function livePath(view: MemberView): LinkPath | null {
  return view.path === "direct" || view.path === "relayed" ? view.path : null;
}

/**
 * The reader and each other member online, in the member list's order (so a
 * member's place never depends on the state of its link), with an edge to
 * each that has a live session. A reader that hides its status (its own row
 * reads offline, `memberViews`) is drawn dimmed, as the members see it.
 */
export function peerLinkMap(
  views: readonly MemberView[],
  labels: PeerLinkMapLabels,
): { nodes: LinkNode[]; edges: LinkEdge[] } {
  const self: LinkNode = { id: PEER_MAP_SELF_NODE, kind: "self", label: labels.you };
  if (views.some((view) => view.isLocal && view.presence === "offline")) self.state = "inactive";
  const nodes: LinkNode[] = [self];
  const edges: LinkEdge[] = [];
  for (const view of views) {
    if (view.isLocal || view.presence !== "online") continue;
    const node: LinkNode = { id: view.accountId, kind: "peer", label: voiceFirstName(view.name) };
    const path = livePath(view);
    if (path !== null) {
      node.path = path;
      if (view.rttMs !== null) node.detail = labels.rtt(view.rttMs);
      edges.push({ from: PEER_MAP_SELF_NODE, to: view.accountId, path, live: false });
    }
    nodes.push(node);
  }
  return { nodes, edges };
}
