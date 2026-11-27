import { describe, expect, it } from "vitest";
import type { ConnectedPeer, ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import { deviceMessages as en } from "../../i18n/catalogs/en/devices";
import { connectedPeerGroups, connectedPeerNames } from "./connectedPeersModel";

const peer = (id: string, extra: Partial<ConnectedPeer> = {}): ConnectedPeer => ({
  endpointId: id.repeat(64), accountId: null, deviceId: null, deviceGeneration: null, isSibling: false,
  kind: "other_server", mirrorSpaceName: null, displayName: null, paths: ["direct"], connectionCount: 1,
  rttMs: null, ...extra });
const snapshot = (peers: ConnectedPeer[]): ConnectedPeersSnapshot => ({
  accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1,
  capturedAtMs: 1000, available: true, partial: false, peers, deviceConnections: [] });

describe("connected peer kinds", () => {
  it("counts a person and an own device as people, and every server kind as a server", () => {
    const data = snapshot([
      peer("1", { kind: "person", accountId: "1".repeat(64) }),
      peer("2", { kind: "own_device", accountId: "a".repeat(64), isSibling: true }),
      peer("3", { kind: "mailbox" }),
      peer("4", { kind: "push_gateway" }),
      peer("5", { kind: "mirror", accountId: "2".repeat(64), mirrorSpaceName: "Book club" }),
      peer("6", { kind: "other_server" }),
    ]);
    const groups = connectedPeerGroups(data);
    expect(groups.people).toHaveLength(2);
    expect(groups.servers.map((row) => row.kind)).toEqual(["mailbox", "push_gateway", "mirror", "other_server"]);
  });
  it("names every server role and keeps Other N for the unnamed endpoint only", () => {
    const data = snapshot([
      peer("1", { kind: "mailbox" }),
      peer("2", { kind: "push_gateway" }),
      peer("3", { kind: "mirror", accountId: "2".repeat(64), mirrorSpaceName: "Book club" }),
      peer("4", { kind: "other_server" }),
    ]);
    const names = connectedPeerNames(data, en, () => null);
    expect([...names.values()]).toEqual([
      en.connectedServerMailbox,
      en.connectedServerPush,
      en.connectedServerMirror("Book club"),
      en.connectedOtherPeer(1),
    ]);
  });
});
