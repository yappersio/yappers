import { describe, expect, it } from "vitest";
import type { ConnectedPeer, ConnectedPeersSnapshot } from "../../../bridge/connectedPeersBridge";
import { ORBIT_INNER, ORBIT_OFFLINE, ORBIT_OUTER, ORBIT_RELAYS, orbitModel, orbitRadius } from "./globeModel";
import { orbitStyleFor } from "./NetworkOrbit";

const peer = (id: string, paths: ConnectedPeer["paths"], rttMs: number | null, extra: Partial<ConnectedPeer> = {}): ConnectedPeer => ({
  endpointId: id.repeat(64), accountId: null, deviceId: null, deviceGeneration: null, isSibling: false,
  displayName: null, paths, connectionCount: 1, rttMs, ...extra });
const snapshot = (peers: ConnectedPeer[]): ConnectedPeersSnapshot => ({ accountId: "a".repeat(64),
  localDeviceId: "b".repeat(64), localDeviceGeneration: 1, capturedAtMs: 1, available: true, partial: false,
  peers, deviceConnections: [] });

describe("connection orbit model", () => {
  it("puts faster links on closer orbits, within the inner and outer rings", () => {
    expect(orbitRadius(1)).toBe(ORBIT_INNER);
    expect(orbitRadius(5000)).toBe(ORBIT_OUTER);
    expect(orbitRadius(10)).toBeLessThan(orbitRadius(300));
    expect(orbitRadius(null)).toBeGreaterThan(ORBIT_INNER);
  });

  it("marks relay-only peers as relayed through the home relay, direct otherwise", () => {
    const model = orbitModel({ snapshot: snapshot([peer("c", ["direct"], 8), peer("d", ["relayed"], 120),
      peer("e", ["direct", "relayed"], 40)]), names: new Map(), youLabel: "PC", homeRelay: "us-1", offlineDevices: [] });
    expect(model.homeRelay).toBe("us-1");
    expect(model.nodes.map((node) => [node.path, node.relay])).toEqual([["direct", null], ["relay", "us-1"], ["direct", null]]);
  });

  it("falls back to the first relay, keeps each peer's orbit stable, and parks offline devices outside", () => {
    const input = { snapshot: snapshot([peer("c", ["direct"], 8, { isSibling: true })]), names: new Map([["c".repeat(64), "Mac"]]),
      youLabel: "PC", homeRelay: null, offlineDevices: [{ id: "x", label: "iMac" }] };
    const first = orbitModel(input), second = orbitModel(input);
    expect(first.homeRelay).toBe(ORBIT_RELAYS[0]!.id);
    expect(first.nodes[0]).toMatchObject({ kind: "device", label: "Mac" });
    expect(first.nodes[0]!.tilt).toBe(second.nodes[0]!.tilt);
    expect(first.nodes[1]).toMatchObject({ path: "offline", radius: ORBIT_OFFLINE, label: "iMac" });
  });

  it("never carries an address or a place", () => {
    const model = orbitModel({ snapshot: snapshot([peer("c", ["relayed"], 50)]), names: new Map(), youLabel: "PC",
      homeRelay: null, offlineDevices: [] });
    const json = JSON.stringify(model);
    expect(json).not.toMatch(/\d+\.\d+\.\d+\.\d+|lat|lon|city/u);
  });

  it("gives each look family its own structure", () => {
    expect(orbitStyleFor("relay")).toBe("wire");
    expect(orbitStyleFor("terminal")).toBe("wire");
    expect(orbitStyleFor("night")).toBe("neon");
    expect(orbitStyleFor("lens")).toBe("neon");
    expect(orbitStyleFor("sky")).toBe("soft");
    expect(orbitStyleFor("horizon")).toBe("soft");
  });
});
