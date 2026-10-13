import type { DeviceSnapshot } from "../../bridge/backend";
import type { ConnectedPeerBinding, ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";

export interface DeviceConnectionView {
  state: "online" | "offline" | "unknown";
  lastSeenMs: number | null;
}
const MAX_LIVE_READING_AGE_MS = 10_000;

/** Signed-in authority and physical live evidence remain separate facts. */
export function deviceConnectionView(device: DeviceSnapshot, binding: ConnectedPeerBinding,
  snapshot: ConnectedPeersSnapshot | null, nowMs: number): DeviceConnectionView {
  if (snapshot === null || snapshot.accountId !== binding.accountId || snapshot.localDeviceId !== binding.localDeviceId ||
      snapshot.localDeviceGeneration !== binding.localDeviceGeneration || snapshot.capturedAtMs > nowMs + 1_000 ||
      nowMs - snapshot.capturedAtMs > MAX_LIVE_READING_AGE_MS) return { state: "unknown", lastSeenMs: null };
  const recorded = snapshot.deviceConnections.find(row => row.deviceId === device.deviceId && row.deviceGeneration === device.deviceGeneration);
  if (device.status !== "active") return { state: "unknown", lastSeenMs: recorded?.lastSeenMs ?? null };
  // A device the reading does not cover yet stays unknown.
  if (recorded === undefined) return { state: "unknown", lastSeenMs: null };
  return { state: recorded.online === true && snapshot.available ? "online"
    : recorded.online === false && snapshot.available && !snapshot.partial ? "offline" : "unknown",
    lastSeenMs: recorded.online === true ? null : recorded.lastSeenMs };
}
