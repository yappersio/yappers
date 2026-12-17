import { describe, expect, it } from "vitest";
import type { ConnectedPeer, ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import { deviceMessages as en } from "../../i18n/catalogs/en/devices";
import { connectedPeerGroups, connectedPeerNames, connectedPeerPath } from "./connectedPeersModel";

const peer = (id: string, extra: Partial<ConnectedPeer> = {}): ConnectedPeer => ({
  endpointId: id.repeat(64), accountId: null, deviceId: null, deviceGeneration: null, isSibling: false,
  kind: "unknown", mirrorSpaceName: null, displayName: null, paths: ["direct"], relayHosts: [],
  directPaths: [], connectedSinceMs: null, purpose: "unknown", purposeAccountId: null,
  purposeDeviceId: null, purposeDeviceGeneration: null, purposeSpaceId: null, purposeSpaceName: null,
  purposeDisplayName: null, connectionCount: 1, rttMs: null, ...extra });
const snapshot = (peers: ConnectedPeer[]): ConnectedPeersSnapshot => ({
  accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1,
  capturedAtMs: 1000, available: true, partial: false, homeRelayHost: null, privateMode: false,
  peers, deviceConnections: [] });

describe("connected peer kinds", () => {
  it("counts a person and an own device as people, and every server kind as a server", () => {
    const data = snapshot([
      peer("1", { kind: "person", accountId: "1".repeat(64), purpose: "friend", purposeAccountId: "1".repeat(64) }),
      peer("2", { kind: "own_device", accountId: "a".repeat(64), isSibling: true }),
      peer("3", { kind: "mailbox", purpose: "mailbox" }),
      peer("4", { kind: "push_gateway", purpose: "push_gateway" }),
      peer("5", { kind: "mirror", accountId: "2".repeat(64), purpose: "mirror",
        purposeSpaceId: "3".repeat(64), purposeSpaceName: "Book club" }),
      peer("6", { kind: "unknown" }),
    ]);
    const groups = connectedPeerGroups(data);
    expect(groups.people).toHaveLength(2);
    expect(groups.servers.map((row) => row.kind)).toEqual(["mailbox", "push_gateway", "mirror"]);
    expect(groups.other.map((row) => row.kind)).toEqual(["unknown"]);
  });
  it("names every purpose and keeps Unknown connection unnumbered", () => {
    const data = snapshot([
      peer("1", { kind: "mailbox", purpose: "mailbox" }),
      peer("2", { kind: "push_gateway", purpose: "push_gateway" }),
      peer("3", { kind: "mirror", accountId: "2".repeat(64), purpose: "mirror",
        purposeSpaceId: "4".repeat(64), purposeSpaceName: "Book club" }),
      peer("4", { kind: "unknown" }),
      peer("5", { kind: "unknown", purpose: "friend_request" }),
    ]);
    const names = connectedPeerNames(data, en, () => null);
    expect([...names.values()]).toEqual([
      en.connectedServerMailbox,
      en.connectedServerPush,
      en.connectedServerMirror("Book club"),
      en.connectedUnknown,
      en.connectedFriendRequest,
    ]);
  });
  it("names this account's own device from its announced name, numbering only unnamed devices", () => {
    const named = peer("1", { kind: "own_device", deviceId: "c".repeat(64), deviceGeneration: 2 });
    const unnamed = peer("2", { kind: "own_device", deviceId: "d".repeat(64), deviceGeneration: 1 });
    const names = connectedPeerNames(snapshot([named, unnamed]), en, () => null,
      (row) => row.deviceId === "c".repeat(64) ? "omarchy" : null);
    expect(names.get(named.endpointId)).toBe("omarchy");
    expect(names.get(unnamed.endpointId)).toBe(en.otherDevice(null));
  });
  it("uses the reported relay host and direct-path class in the caption", () => {
    expect(connectedPeerPath(peer("1", { directPaths: ["direct_lan"] }), en)).toBe(en.connectedDirectLan);
    expect(connectedPeerPath(peer("2", { directPaths: ["direct_internet"] }), en)).toBe(en.connectedDirectInternet);
    expect(connectedPeerPath(peer("3", { paths: ["relayed"], relayHosts: ["eu-1.relay.yappers.io"] }), en))
      .toBe(en.connectedRelayHost("eu-1"));
    expect(connectedPeerPath(peer("4", { paths: ["relayed"], relayHosts: ["relay.example"] }), en))
      .toBe(en.connectedRelayHost("relay.example"));
  });
});
