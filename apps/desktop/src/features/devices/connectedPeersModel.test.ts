import { describe, expect, it } from "vitest";
import type { DeviceSnapshot } from "../../bridge/backend";
import type { ConnectedPeer, ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import { deviceMessages as en } from "../../i18n/catalogs/en/devices";
import { connectedPeerGroups, connectedPeerNames, connectedPeerPath } from "./connectedPeersModel";

const device = (id: string, name: string | null, deviceGeneration = 1): DeviceSnapshot => ({
  deviceId: id.repeat(64), deviceGeneration, status: "active", isLocal: false,
  irohEndpointId: null, name, platform: null, addedAtMs: null, lastActiveAtMs: null,
  unused: false, unseenSinceRestore: false, inactive: false,
});

const peer = (id: string, extra: Partial<ConnectedPeer> = {}): ConnectedPeer => ({
  endpointId: id.repeat(64), accountId: null, deviceId: null, deviceGeneration: null, isSibling: false,
  kind: "unknown", mirrorSpaceName: null, displayName: null, paths: ["direct"], relayHosts: [],
  directPaths: [], connectedSinceMs: null, purpose: "unknown", purposeAccountId: null,
  purposeDeviceId: null, purposeDeviceGeneration: null, purposeSpaceId: null, purposeSpaceName: null,
  purposeDisplayName: null, connectionCount: 1, rttMs: null, ...extra });
const snapshot = (peers: ConnectedPeer[]): ConnectedPeersSnapshot => ({
  accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1,
  capturedAtMs: 1000, available: true, partial: false, settling: false, homeRelayHost: null, privateMode: false,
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
      [device("c", "omarchy", 2), device("d", null)]);
    expect(names.get(named.endpointId)).toBe("omarchy");
    expect(names.get(unnamed.endpointId)).toBe(en.otherDevice(null));
  });
  it("numbers unnamed siblings by the full roster, not connection order", () => {
    const first = device("e", null);
    const second = device("f", null);
    const firstPeer = peer("1", { kind: "own_device", deviceId: first.deviceId, deviceGeneration: 1 });
    const secondPeer = peer("2", { kind: "own_device", deviceId: second.deviceId, deviceGeneration: 1 });
    for (const order of [[firstPeer, secondPeer], [secondPeer, firstPeer]]) {
      const names = connectedPeerNames(snapshot(order), en, () => null, [second, first]);
      expect(names.get(firstPeer.endpointId)).toBe(en.otherDevice(1));
      expect(names.get(secondPeer.endpointId)).toBe(en.otherDevice(2));
    }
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
