import { describe, expect, it } from "vitest";
import type { DeviceSnapshot } from "../../bridge/backend";
import type { ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import { deviceConnectionLastSeenMs, deviceConnectionView, type DeviceConnectionView } from "./deviceConnectionModel";
const binding = { accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1 };
const device: DeviceSnapshot = { unused: false, unseenSinceRestore: false, inactive: false, deviceId: "c".repeat(64), deviceGeneration: 1, status: "active", isLocal: false,
  irohEndpointId: "d".repeat(64), name: null, platform: null, addedAtMs: 999, lastActiveAtMs: 999 };
const value = (): ConnectedPeersSnapshot => ({ ...binding, capturedAtMs: 1000, available: true, partial: false, settling: false,
  homeRelayHost: null, privateMode: false, peers: [],
  deviceConnections: [{ deviceId: device.deviceId, deviceGeneration: 1, online: false, lastSeenMs: null }] });
describe("device authority is not live status", () => {
  it("hides last seen while checking a complete reading", () => {
    const snapshot = { ...value(), settling: true };
    snapshot.deviceConnections[0].online = null;
    const view = deviceConnectionView(device, binding, snapshot, 1000);
    expect(view).toEqual({ state: "checking", lastSeenMs: null });
    expect(deviceConnectionLastSeenMs(device, view)).toBeNull();
    expect(deviceConnectionView(device, binding, { ...snapshot, partial: true }, 1000).state).toBe("unknown");
  });
  it("an authorized offline device stays offline with no time inferred from added/legacy active metadata", () => {
    expect(deviceConnectionView(device, binding, value(), 1000)).toEqual({ state: "offline", lastSeenMs: null });
  });
  it("uses actual sampled connection and only the exact generation's locally observed contact time", () => {
    const snapshot = value(); snapshot.deviceConnections[0] = { ...snapshot.deviceConnections[0], online: true, lastSeenMs: 1000 };
    expect(deviceConnectionView(device, binding, snapshot, 1000)).toEqual({ state: "online", lastSeenMs: null });
    snapshot.deviceConnections[0].online = false;
    expect(deviceConnectionView(device, binding, snapshot, 1000)).toEqual({ state: "offline", lastSeenMs: 1000 });
    expect(deviceConnectionView({ ...device, deviceGeneration: 2 }, binding, snapshot, 1000).lastSeenMs).toBeNull();
  });
  it("drops live claims on stale, future, unavailable, wrong-account and changed-reader observations", () => {
    const snapshot = value(); snapshot.deviceConnections[0].online = true;
    for (const stale of [{ ...snapshot, capturedAtMs: -10_000 }, { ...snapshot, capturedAtMs: 3000 },
      { ...snapshot, accountId: "e".repeat(64) }, { ...snapshot, localDeviceGeneration: 2 }, { ...snapshot, available: false }]) {
      expect(deviceConnectionView(device, binding, stale, 1000).state).toBe("unknown");
    }
  });
  it("authority state never invents physical offline and exact history remains available", () => {
    const snapshot = value(); snapshot.deviceConnections[0] = { ...snapshot.deviceConnections[0], online: null, lastSeenMs: 900 };
    for (const status of ["inactive", "revoked", "conflict"] as const) {
      expect(deviceConnectionView({ ...device, status }, binding, snapshot, 1000))
        .toEqual({ state: "unknown", lastSeenMs: 900 });
    }
  });
  it("a device the reading does not cover stays unknown, even with a live sibling endpoint", () => {
    const snapshot = value(); snapshot.deviceConnections = [];
    snapshot.peers = [{ endpointId: device.irohEndpointId!, accountId: binding.accountId, deviceId: device.deviceId, deviceGeneration: 1,
      isSibling: true, kind: "own_device", mirrorSpaceName: null, displayName: null, paths: ["unknown"],
      relayHosts: [], directPaths: [], connectedSinceMs: null, purpose: "space_member",
      purposeAccountId: binding.accountId, purposeDeviceId: device.deviceId, purposeDeviceGeneration: 1,
      purposeSpaceId: null, purposeSpaceName: null, purposeDisplayName: null, connectionCount: 1,
      rttMs: null }];
    expect(deviceConnectionView(device, binding, snapshot, 1000)).toEqual({ state: "unknown", lastSeenMs: null });
  });
  it("absence from a partial or unavailable transport reading remains unknown and restart has no invented history", () => {
    const snapshot = value();
    expect(deviceConnectionView(device, binding, { ...snapshot, partial: true }, 1000).state).toBe("unknown");
    expect(deviceConnectionView(device, binding, { ...snapshot, available: false }, 1000).state).toBe("unknown");
    snapshot.deviceConnections = [];
    expect(deviceConnectionView(device, binding, { ...snapshot, partial: true }, 1000)).toEqual({ state: "unknown", lastSeenMs: null });
    expect(deviceConnectionView(device, binding, null, 1000)).toEqual({ state: "unknown", lastSeenMs: null });
  });
});

describe("one last-seen reading for status and the date row (#79)", () => {
  const snapshot = value();
  snapshot.deviceConnections[0] = { ...snapshot.deviceConnections[0], online: false, lastSeenMs: 5000 };
  const offline: DeviceConnectionView = deviceConnectionView(device, binding, snapshot, 5000);
  it("suppresses the historical date while online", () => {
    const online: DeviceConnectionView = { state: "online", lastSeenMs: null };
    expect(deviceConnectionLastSeenMs({ ...device, lastActiveAtMs: 999 }, online)).toBeNull();
  });
  it("shows the freshest known time when offline", () => {
    expect(deviceConnectionLastSeenMs({ ...device, lastActiveAtMs: 999 }, offline)).toBe(5000);
    expect(deviceConnectionLastSeenMs({ ...device, lastActiveAtMs: 6000 }, offline)).toBe(6000);
    expect(deviceConnectionLastSeenMs({ ...device, lastActiveAtMs: 999 }, { state: "offline", lastSeenMs: null })).toBe(999);
  });
});
