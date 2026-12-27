import { describe, expect, it } from "vitest";
import type { ConnectedPeer, ConnectedPeersSnapshot } from "../../../bridge/connectedPeersBridge";
import { ORBIT_INNER, ORBIT_OFFLINE, ORBIT_OUTER, ORBIT_RELAYS, ORBIT_SERVER, orbitModel, orbitRadius } from "./globeModel";
import { LOOK_IDS, orbitFamilyForLook } from "../../../shared/theme/experiences";
import { orbitMotion } from "../../../shared/theme/orbitStyle";

const peer = (id: string, paths: ConnectedPeer["paths"], rttMs: number | null, extra: Partial<ConnectedPeer> = {}): ConnectedPeer => ({
  endpointId: id.repeat(64), accountId: null, deviceId: null, deviceGeneration: null, isSibling: false,
  kind: "person", mirrorSpaceName: null, displayName: null, paths, relayHosts: [], directPaths: [],
  connectedSinceMs: null, purpose: "friend", purposeAccountId: null, purposeDeviceId: null,
  purposeDeviceGeneration: null, purposeSpaceId: null, purposeSpaceName: null, purposeDisplayName: null,
  connectionCount: 1, rttMs, ...extra });
const snapshot = (peers: ConnectedPeer[]): ConnectedPeersSnapshot => ({ accountId: "a".repeat(64),
  localDeviceId: "b".repeat(64), localDeviceGeneration: 1, capturedAtMs: 1, available: true, partial: false, settling: false,
  homeRelayHost: null, privateMode: false, peers, deviceConnections: [] });

describe("connection orbit model", () => {
  it("puts faster links on closer orbits, within the inner and outer rings", () => {
    expect(orbitRadius(1)).toBe(ORBIT_INNER);
    expect(orbitRadius(5000)).toBe(ORBIT_OUTER);
    expect(orbitRadius(10)).toBeLessThan(orbitRadius(300));
    expect(orbitRadius(null)).toBeGreaterThan(ORBIT_INNER);
  });

  it("uses each peer's real relay and direct-path class", () => {
    const model = orbitModel({ snapshot: snapshot([
      peer("c", ["direct"], 8, { directPaths: ["direct_lan"] }),
      peer("d", ["relayed"], 120, { relayHosts: ["eu-1.relay.yappers.io"] }),
      peer("e", ["relayed"], 40, { relayHosts: ["relay.example"] }),
      peer("f", ["direct", "relayed"], 40),
    ]), names: new Map(), youLabel: "PC", homeRelayHost: "us-1.relay.yappers.io", offlineDevices: [] });
    expect(model.homeRelay).toBe("us-1");
    expect(model.nodes.map((node) => [node.path, node.relay])).toEqual([
      ["direct", null], ["relay", "eu-1"], ["relay", "relay:relay.example"], ["direct", null],
    ]);
    expect(model.nodes[0]!.direct).toBe("direct_lan");
    expect(model.relays.map((relay) => relay.host)).toEqual([
      "eu-1.relay.yappers.io", "us-1.relay.yappers.io", "relay.example",
    ]);
  });

  it("draws our servers outside the people orbits, beside their relay", () => {
    const model = orbitModel({ snapshot: snapshot([
      peer("m", ["relayed"], 90, { kind: "mailbox", purpose: "mailbox", relayHosts: ["eu-1.relay.yappers.io"] }),
    ]), names: new Map([["m".repeat(64), "Mailbox"]]), youLabel: "PC", homeRelayHost: null, offlineDevices: [] });
    expect(model.nodes[0]).toMatchObject({ kind: "server", radius: ORBIT_SERVER, relay: "eu-1", label: "Mailbox" });
  });

  it("falls back to the first relay, keeps each peer's orbit stable, and parks offline devices outside", () => {
    const input = { snapshot: snapshot([peer("c", ["direct"], 8, { isSibling: true, kind: "own_device" })]),
      names: new Map([["c".repeat(64), "Mac"]]), youLabel: "PC", homeRelayHost: null,
      offlineDevices: [{ id: "x", label: "iMac" }] };
    const first = orbitModel(input), second = orbitModel(input);
    expect(first.homeRelay).toBe(ORBIT_RELAYS[0]!.id);
    expect(first.nodes[0]).toMatchObject({ kind: "device", label: "Mac" });
    expect(first.nodes[0]!.tilt).toBe(second.nodes[0]!.tilt);
    expect(first.nodes[1]).toMatchObject({ path: "offline", radius: ORBIT_OFFLINE, label: "iMac" });
  });

  it("never carries an address or a place", () => {
    const model = orbitModel({ snapshot: snapshot([peer("c", ["relayed"], 50,
      { relayHosts: ["eu-1.relay.yappers.io"] })]), names: new Map(), youLabel: "PC",
    homeRelayHost: null, offlineDevices: [] });
    const json = JSON.stringify(model);
    expect(json).not.toMatch(/\d+\.\d+\.\d+\.\d+|lat|lon|city|:443/u);
  });

  it("gives every look id its own galaxy family", () => {
    const expected = {
      "sky-light": "sky", "sky-dark": "sky", "night-dark": "night",
      "lens-light": "lens", "lens-dark": "lens", "horizon-dark": "horizon",
      "pixel-light": "pixel", "pixel-dark": "pixel", "relay-dark": "relay",
      "terminal-dark": "terminal",
    } as const;
    for (const look of LOOK_IDS) expect(orbitFamilyForLook(look)).toBe(expected[look]);
    expect(orbitMotion(true)).toBe(0);
    expect(orbitMotion(false)).toBe(1);
  });
});
