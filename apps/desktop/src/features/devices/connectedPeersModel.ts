import type { ConnectedPeer, ConnectedPeerBinding, ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import type { LinkEdge, LinkNode } from "../../shared/theme/decorSlots";
import type { MessageCatalog } from "../../i18n/types";

export function connectedBindingKey(binding: ConnectedPeerBinding): string {
  return JSON.stringify([binding.accountId, binding.localDeviceId, binding.localDeviceGeneration]);
}

/**
 * People and servers, from the snapshot's own kinds: a server never counts as a connected person
 * and never shares the people list, whatever its route happens to be.
 */
export function connectedPeerGroups(snapshot: ConnectedPeersSnapshot): {
  people: ConnectedPeer[]; servers: ConnectedPeer[];
} {
  const people: ConnectedPeer[] = [];
  const servers: ConnectedPeer[] = [];
  for (const peer of snapshot.peers) {
    (peer.kind === "person" || peer.kind === "own_device" ? people : servers).push(peer);
  }
  return { people, servers };
}

/**
 * Every connected peer's name, by endpoint: the name it gave, else the friend's name this account
 * knows it by, else "Another device" for one of this account's devices (numbered when there are
 * several), else a known server's role ("Mailbox", "Space mirror: Book club"), else a short
 * numbered label ("Other 1"). An id is never shown.
 */
export function connectedPeerNames(
  snapshot: ConnectedPeersSnapshot,
  text: MessageCatalog["devices"],
  contactName: (accountId: string) => string | null,
): Map<string, string> {
  const known = (peer: ConnectedPeer) =>
    peer.displayName !== null && peer.displayName.trim() !== "" ? peer.displayName
      : peer.accountId !== null ? contactName(peer.accountId) : null;
  const serverName = (peer: ConnectedPeer): string | null => {
    switch (peer.kind) {
      case "mailbox": return text.connectedServerMailbox;
      case "push_gateway": return text.connectedServerPush;
      case "mirror": return text.connectedServerMirror(peer.mirrorSpaceName ?? "");
      default: return null;
    }
  };
  const siblings = snapshot.peers.filter((peer) => peer.kind === "own_device" && known(peer) === null);
  const names = new Map<string, string>();
  let others = 0;
  for (const peer of snapshot.peers) {
    const sibling = siblings.indexOf(peer);
    names.set(peer.endpointId, serverName(peer) ?? known(peer)
      ?? (sibling >= 0 ? text.otherDevice(siblings.length > 1 ? sibling + 1 : null)
        : text.connectedOtherPeer(++others)));
  }
  return names;
}

export function connectedPeerPath(peer: ConnectedPeer, text: MessageCatalog["devices"]): string {
  return peer.paths.map((path) => text.connectedPath(path)).join(" · ");
}

export function connectedPeersMap(snapshot: ConnectedPeersSnapshot, text: MessageCatalog["devices"],
  names: ReadonlyMap<string, string>): {
  nodes: LinkNode[]; edges: LinkEdge[];
} {
  const nodes: LinkNode[] = [{ id: "self", kind: "self", label: text.localDevice }];
  const edges: LinkEdge[] = [];
  for (const peer of snapshot.peers) {
    const path = peer.paths.length === 1 && peer.paths[0] !== "unknown" ? peer.paths[0] : null;
    const kind = peer.kind === "own_device" ? "device" : peer.kind === "person" ? "peer" : "server";
    nodes.push({ id: peer.endpointId, kind,
      label: names.get(peer.endpointId) ?? "", ...(path === null ? {} : { path }),
      ...(path === null ? { detail: text.connectedHeldPath(connectedPeerPath(peer, text)) } : {}) });
    edges.push({ from: "self", to: peer.endpointId, path, live: false, connected: true });
  }
  return { nodes, edges };
}
