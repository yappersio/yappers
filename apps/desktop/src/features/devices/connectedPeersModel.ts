import type { ConnectedPeer, ConnectedPeerBinding, ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import type { LinkEdge, LinkNode } from "../../shared/theme/decorSlots";
import type { MessageCatalog } from "../../i18n/types";

export function connectedBindingKey(binding: ConnectedPeerBinding): string {
  return JSON.stringify([binding.accountId, binding.localDeviceId, binding.localDeviceGeneration]);
}

export function connectedPeerName(peer: ConnectedPeer, text: MessageCatalog["devices"]): string {
  if (peer.displayName !== null && peer.displayName.trim() !== "") return peer.displayName;
  if (peer.isSibling && peer.deviceId !== null) return text.deviceName(peer.deviceId.slice(0, 7));
  return text.connectedUnknownPeer(peer.endpointId.slice(0, 8));
}

export function connectedPeerPath(peer: ConnectedPeer, text: MessageCatalog["devices"]): string {
  return peer.paths.map((path) => text.connectedPath(path)).join(" · ");
}

export function connectedPeersMap(snapshot: ConnectedPeersSnapshot, text: MessageCatalog["devices"]): {
  nodes: LinkNode[]; edges: LinkEdge[];
} {
  const nodes: LinkNode[] = [{ id: "self", kind: "self", label: text.localDevice }];
  const edges: LinkEdge[] = [];
  for (const peer of snapshot.peers) {
    const path = peer.paths.length === 1 && peer.paths[0] !== "unknown" ? peer.paths[0] : null;
    nodes.push({ id: peer.endpointId, kind: peer.isSibling ? "device" : "peer",
      label: connectedPeerName(peer, text), ...(path === null ? {} : { path }),
      ...(path === null ? { detail: text.connectedHeldPath(connectedPeerPath(peer, text)) } : {}) });
    edges.push({ from: "self", to: peer.endpointId, path, live: false, connected: true });
  }
  return { nodes, edges };
}
