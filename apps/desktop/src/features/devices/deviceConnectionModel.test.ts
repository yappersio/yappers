import { describe, expect, it } from "vitest";
import type { DeviceSnapshot } from "../../bridge/backend";
import type { ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import { deviceConnectionView } from "./deviceConnectionModel";
const binding = { accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1 };
const device: DeviceSnapshot = { deviceId: "c".repeat(64), deviceGeneration: 1, status: "active", isLocal: false,
  irohEndpointId: "d".repeat(64), name: null, platform: null, addedAtMs: 999, lastActiveAtMs: 999 };
const value = (): ConnectedPeersSnapshot => ({ ...binding, capturedAtMs: 1000, available: true, partial: false, peers: [],
  deviceConnections: [{ deviceId: device.deviceId, deviceGeneration: 1, online: false, lastSeenMs: null }] });
describe("device authority is not live status", () => {
  it("an authorized offline device stays offline with no time inferred from added/legacy active metadata", () => {
    expect(deviceConnectionView(device, binding, value(), 1000)).toEqual({ state: "offline", lastSeenMs: null });
  });
  it("uses actual sampled connection and only the exact generation's locally observed contact time", () => {
    const snapshot = value(); snapshot.deviceConnections![0] = { ...snapshot.deviceConnections![0], online: true, lastSeenMs: 1000 };
    expect(deviceConnectionView(device, binding, snapshot, 1000)).toEqual({ state: "online", lastSeenMs: null });
    snapshot.deviceConnections![0].online = false;
    expect(deviceConnectionView(device, binding, snapshot, 1000)).toEqual({ state: "offline", lastSeenMs: 1000 });
    expect(deviceConnectionView({ ...device, deviceGeneration: 2 }, binding, snapshot, 1000).lastSeenMs).toBeNull();
  });
  it("drops live claims on stale, future, unavailable, wrong-account and changed-reader observations", () => {
    const snapshot = value(); snapshot.deviceConnections![0].online = true;
    for (const stale of [{ ...snapshot, capturedAtMs: -10_000 }, { ...snapshot, capturedAtMs: 3000 },
      { ...snapshot, accountId: "e".repeat(64) }, { ...snapshot, localDeviceGeneration: 2 }, { ...snapshot, available: false }]) {
      expect(deviceConnectionView(device, binding, stale, 1000).state).toBe("unknown");
    }
  });
  it("authority state never invents physical offline and exact history remains available", () => {
    const snapshot = value(); snapshot.deviceConnections![0] = { ...snapshot.deviceConnections![0], online: null, lastSeenMs: 900 };
    for (const status of ["inactive", "revoked", "conflict"] as const) {
      expect(deviceConnectionView({ ...device, status }, binding, snapshot, 1000))
        .toEqual({ state: "unknown", lastSeenMs: 900 });
    }
  });
  it("only exact current sibling identities, endpoint and nonzero held counts may prove live on an older bridge", () => {
    const snapshot = value(); delete snapshot.deviceConnections;
    snapshot.peers = [{ endpointId: device.irohEndpointId!, accountId: binding.accountId, deviceId: device.deviceId, deviceGeneration: 1,
      isSibling: true, displayName: null, paths: ["unknown"], connectionCount: 1, rttMs: null }];
    expect(deviceConnectionView(device, binding, snapshot, 1000).state).toBe("online");
    for (const change of [{ isSibling: false }, { deviceGeneration: 2 }, { connectionCount: 0 }]) {
      expect(deviceConnectionView(device, binding, { ...snapshot, peers: [{ ...snapshot.peers[0], ...change }] }, 1000).state).toBe("unknown");
    }
    expect(deviceConnectionView(device, binding, { ...snapshot, peers: [{ ...snapshot.peers[0], endpointId: "f".repeat(64) }] }, 1000).state)
      .toBe("unknown");
    expect(deviceConnectionView({ ...device, irohEndpointId: null }, binding, { ...snapshot, peers: [] }, 1000).state)
      .toBe("unknown");
  });
  it("absence from a partial or unavailable transport reading remains unknown and restart has no invented history", () => {
    const snapshot = value();
    expect(deviceConnectionView(device, binding, { ...snapshot, partial: true }, 1000).state).toBe("unknown");
    expect(deviceConnectionView(device, binding, { ...snapshot, available: false }, 1000).state).toBe("unknown");
    delete snapshot.deviceConnections;
    expect(deviceConnectionView(device, binding, { ...snapshot, partial: true }, 1000)).toEqual({ state: "unknown", lastSeenMs: null });
    expect(deviceConnectionView(device, binding, null, 1000)).toEqual({ state: "unknown", lastSeenMs: null });
  });
});
