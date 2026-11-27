import type { ConnectedPeer, ConnectedPeerBinding, ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import type { MessageCatalog } from "../../i18n/types";

export function connectedBindingKey(binding: ConnectedPeerBinding): string {
  return JSON.stringify([binding.accountId, binding.localDeviceId, binding.localDeviceGeneration]);
}

/**
 * Every connected peer's name, by endpoint: the name it gave, else the friend's name this account
 * knows it by, else "Another device" for one of this account's devices (numbered when there are
 * several), else a short numbered label ("Other 1"), so the map's labels fit under their nodes and
 * never cut "Unknown" in half. An id is never shown.
 */
export function connectedPeerNames(
  snapshot: ConnectedPeersSnapshot,
  text: MessageCatalog["devices"],
  contactName: (accountId: string) => string | null,
): Map<string, string> {
  const known = (peer: ConnectedPeer) =>
    peer.displayName !== null && peer.displayName.trim() !== "" ? peer.displayName
      : peer.accountId !== null ? contactName(peer.accountId) : null;
  const siblings = snapshot.peers.filter((peer) => peer.isSibling && known(peer) === null);
  const names = new Map<string, string>();
  let others = 0;
  for (const peer of snapshot.peers) {
    const sibling = siblings.indexOf(peer);
    names.set(peer.endpointId, known(peer)
      ?? (sibling >= 0 ? text.otherDevice(siblings.length > 1 ? sibling + 1 : null)
        : text.connectedOtherPeer(++others)));
  }
  return names;
}

export function connectedPeerPath(peer: ConnectedPeer, text: MessageCatalog["devices"]): string {
  return peer.paths.map((path) => text.connectedPath(path)).join(" · ");
}
