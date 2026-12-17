import type { DeviceSnapshot } from "../../bridge/backend";
import type { ConnectedPeer, ConnectedPeerBinding, ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import type { MessageCatalog } from "../../i18n/types";
import { deviceDisplayName } from "./deviceModel";
import { relayLabelForHost } from "./globe/globeModel";

export function connectedBindingKey(binding: ConnectedPeerBinding): string {
  return JSON.stringify([binding.accountId, binding.localDeviceId, binding.localDeviceGeneration]);
}

/**
 * People, our servers, and everything else. A server never counts as a connected person; an
 * unknown or request-only endpoint is listed apart from both and is never numbered as a person.
 */
export function connectedPeerGroups(snapshot: ConnectedPeersSnapshot): {
  people: ConnectedPeer[];
  servers: ConnectedPeer[];
  other: ConnectedPeer[];
} {
  const people: ConnectedPeer[] = [];
  const servers: ConnectedPeer[] = [];
  const other: ConnectedPeer[] = [];
  for (const peer of snapshot.peers) {
    if (peer.kind === "person" || peer.kind === "own_device") people.push(peer);
    else if (peer.kind === "mailbox" || peer.kind === "push_gateway" || peer.kind === "mirror") servers.push(peer);
    else other.push(peer);
  }
  return { people, servers, other };
}

/**
 * Every connected peer's name, by endpoint. The purpose tag the authenticating protocol attached
 * is the first source; a known server role or the Space/member name follows it. One of the
 * account's own devices matched in the full device roster takes the same `deviceDisplayName` the
 * ledger and Device details show (else any identity name), so unnamed siblings keep the same
 * numbering in every view. "Unknown connection" is reserved for an endpoint no protocol has
 * authenticated, never numbered.
 */
export function connectedPeerNames(
  snapshot: ConnectedPeersSnapshot,
  text: MessageCatalog["devices"],
  contactName: (accountId: string) => string | null,
  devices: readonly DeviceSnapshot[] = [],
): Map<string, string> {
  const known = (peer: ConnectedPeer) =>
    peer.displayName !== null && peer.displayName.trim() !== "" ? peer.displayName
      : peer.purposeAccountId !== null ? contactName(peer.purposeAccountId) : null;
  const siblingName = (peer: ConnectedPeer): string | null => {
    const device = peer.deviceId === null || peer.deviceGeneration === null
      ? undefined
      : devices.find((row) =>
        row.deviceId === peer.deviceId && row.deviceGeneration === peer.deviceGeneration);
    return (device === undefined ? null : deviceDisplayName(device, devices, text)) ?? known(peer);
  };
  const name = (peer: ConnectedPeer): string => {
    switch (peer.purpose) {
      case "space_member":
        return peer.purposeDisplayName ?? known(peer) ?? text.connectedMember;
      case "friend":
        return known(peer) ?? text.connectedFriend;
      case "bot":
        return peer.purposeDisplayName ?? known(peer) ?? text.connectedBot;
      case "mailbox": return text.connectedServerMailbox;
      case "push_gateway": return text.connectedServerPush;
      case "mirror": {
        const space = peer.purposeSpaceName ?? peer.mirrorSpaceName;
        return space === null ? text.connectedServerMirrorGeneric : text.connectedServerMirror(space);
      }
      case "pairing": return text.connectedPairing;
      case "friend_request": return text.connectedFriendRequest;
      case "join_request": return text.connectedJoinRequest;
      case "unknown": return text.connectedUnknown;
    }
  };
  const siblings = snapshot.peers.filter((peer) => peer.kind === "own_device" && siblingName(peer) === null);
  const names = new Map<string, string>();
  for (const peer of snapshot.peers) {
    if (peer.kind === "own_device") {
      const sibling = siblings.indexOf(peer);
      names.set(peer.endpointId, siblingName(peer)
        ?? text.otherDevice(siblings.length > 1 ? sibling + 1 : null));
    } else {
      names.set(peer.endpointId, name(peer));
    }
  }
  return names;
}

/** The route in words, with only a relay host or a direct-path class -- never an address. */
export function connectedPeerPath(peer: ConnectedPeer, text: MessageCatalog["devices"]): string {
  if (peer.directPaths.includes("direct_internet")) return text.connectedDirectInternet;
  if (peer.directPaths.includes("direct_lan")) return text.connectedDirectLan;
  if (peer.relayHosts.length > 0) return text.connectedRelayHost(relayLabelForHost(peer.relayHosts[0]!));
  if (peer.paths.includes("direct")) return text.connectedPath("direct");
  if (peer.paths.includes("relayed")) return text.connectedPath("relayed");
  return text.connectedPath("unknown");
}

/** A Space member's row says which Space, after their name. */
export function connectedPeerContext(peer: ConnectedPeer): string | null {
  if (peer.purpose === "space_member" || peer.purpose === "mirror" || peer.purpose === "join_request" ||
    peer.purpose === "bot") return peer.purposeSpaceName;
  return null;
}
