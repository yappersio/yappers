import type { DeviceSnapshot } from "../../bridge/backend";
import type { ConnectedPeerBinding, ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";

export interface DeviceConnectionView {
  state: "online" | "offline" | "checking" | "unknown";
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
  if (recorded.online === null && snapshot.available && !snapshot.partial && snapshot.settling)
    return { state: "checking", lastSeenMs: null };
  return { state: recorded.online === true && snapshot.available ? "online"
    : recorded.online === false && snapshot.available && !snapshot.partial ? "offline" : "unknown",
    lastSeenMs: recorded.online === true ? null : recorded.lastSeenMs };
}

/**
 * #79: the last-seen time both the status cue and the Last seen row show. Online suppresses the
 * historical snapshot date; offline or unknown shows the freshest known time from the same
 * live reading or, when it never observed a contact, the snapshot's declaration time.
 */
export function deviceConnectionLastSeenMs(device: DeviceSnapshot, connection: DeviceConnectionView): number | null {
  if (connection.state === "online" || connection.state === "checking") return null;
  if (connection.lastSeenMs === null) return device.lastActiveAtMs;
  if (device.lastActiveAtMs === null) return connection.lastSeenMs;
  return Math.max(connection.lastSeenMs, device.lastActiveAtMs);
}
