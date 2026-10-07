import { invoke } from "@tauri-apps/api/core";
import {
  array, assertBoolean, assertClosedValue, assertOptionalScopedId, assertOptionalString,
  assertSafeCount, assertScopedId, exactKeys, record, U32_MAX,
} from "./scopedValidation";

export const CONNECTED_PEER_PATHS = ["direct", "relayed", "unknown"] as const;
export type ConnectedPeerPath = (typeof CONNECTED_PEER_PATHS)[number];
export interface ConnectedPeerBinding {
  accountId: string;
  localDeviceId: string;
  localDeviceGeneration: number;
}
/** One currently held authenticated endpoint; several connections may share it. */
export interface ConnectedPeer {
  endpointId: string;
  accountId: string | null;
  deviceId: string | null;
  deviceGeneration: number | null;
  isSibling: boolean;
  displayName: string | null;
  paths: ConnectedPeerPath[];
  connectionCount: number;
  /** Shortest current reported round trip among this endpoint's held connections. */
  rttMs: number | null;
}
export interface DeviceConnectionObservation {
  deviceId: string;
  deviceGeneration: number;
  online: boolean | null;
  lastSeenMs: number | null;
}
export interface ConnectedPeersSnapshot extends ConnectedPeerBinding {
  capturedAtMs: number;
  /** False when this device's current endpoint has no observation registry. */
  available: boolean;
  /** Observation capacity was reached; displayed peers are a lower bound. */
  partial: boolean;
  peers: ConnectedPeer[];
  /** Absent on an older local native bridge; no invented observations. */
  deviceConnections?: DeviceConnectionObservation[];
}

function peer(value: unknown): ConnectedPeer {
  const row = record(value, "Connected peer");
  exactKeys(row, ["endpointId", "accountId", "deviceId", "deviceGeneration", "isSibling",
    "displayName", "paths", "connectionCount", "rttMs"], "Connected peer");
  assertScopedId(row.endpointId, "Connected endpointId");
  assertOptionalScopedId(row.accountId, "Connected accountId");
  assertOptionalScopedId(row.deviceId, "Connected deviceId");
  if (row.deviceGeneration !== null) assertSafeCount(row.deviceGeneration, "Connected device generation", U32_MAX);
  if (row.deviceGeneration === 0) throw new Error("Connected device generation is zero");
  if ((row.deviceId === null) !== (row.deviceGeneration === null)) throw new Error("Incomplete connected device binding");
  assertBoolean(row.isSibling, "Connected sibling");
  assertOptionalString(row.displayName, "Connected display name");
  if (row.displayName !== null && [...row.displayName].length > 128) throw new Error("Connected name too long");
  const paths = array(row.paths, "Connected paths").map((path) => {
    assertClosedValue(path, CONNECTED_PEER_PATHS, "Connected path");
    return path;
  });
  if (paths.length === 0 || new Set(paths).size !== paths.length) throw new Error("Invalid connected paths");
  assertSafeCount(row.connectionCount, "Connected count", 1024);
  if (row.connectionCount === 0) throw new Error("Connected endpoint has no connection");
  if (row.rttMs !== null) assertSafeCount(row.rttMs, "Connected round trip", U32_MAX);
  return { endpointId: row.endpointId, accountId: row.accountId, deviceId: row.deviceId,
    deviceGeneration: row.deviceGeneration, isSibling: row.isSibling, displayName: row.displayName,
    paths, connectionCount: row.connectionCount, rttMs: row.rttMs };
}

export function parseConnectedPeers(value: unknown, binding: ConnectedPeerBinding): ConnectedPeersSnapshot {
  const row = record(value, "Connected peers");
  exactKeys(row, ["accountId", "localDeviceId", "localDeviceGeneration", "capturedAtMs",
    "available", "partial", "peers", ...(row.deviceConnections === undefined ? [] : ["deviceConnections"])], "Connected peers");
  assertScopedId(row.accountId, "Connected local account");
  assertScopedId(row.localDeviceId, "Connected local device");
  assertSafeCount(row.localDeviceGeneration, "Connected local device generation", U32_MAX);
  if (row.localDeviceGeneration === 0) throw new Error("Connected local device generation is zero");
  if (row.accountId !== binding.accountId || row.localDeviceId !== binding.localDeviceId ||
    row.localDeviceGeneration !== binding.localDeviceGeneration) throw new Error("Connected peer reader changed");
  assertSafeCount(row.capturedAtMs, "Connected capture time");
  assertBoolean(row.available, "Connected availability");
  assertBoolean(row.partial, "Connected partial");
  const peers = array(row.peers, "Connected peer rows").map(peer);
  if (peers.length > 1024 || new Set(peers.map((item) => item.endpointId)).size !== peers.length ||
    (!row.available && peers.length !== 0)) throw new Error("Invalid connected peer inventory");
  if (peers.some((item) => item.isSibling && (item.accountId !== row.accountId || item.deviceId === null))) {
    throw new Error("Invalid sibling identity");
  }
  const deviceConnections = row.deviceConnections === undefined ? undefined : array(row.deviceConnections, "Device connection observations").map((value) => {
    const item = record(value, "Device connection observation");
    exactKeys(item, ["deviceId", "deviceGeneration", "online", "lastSeenMs"], "Device connection observation");
    assertScopedId(item.deviceId, "Observed device");
    assertSafeCount(item.deviceGeneration, "Observed generation", U32_MAX);
    if (item.deviceGeneration === 0) throw new Error("Observed generation is zero");
    if (item.online !== null) assertBoolean(item.online, "Observed online");
    if (item.lastSeenMs !== null) assertSafeCount(item.lastSeenMs, "Observed last seen");
    return { deviceId: item.deviceId, deviceGeneration: item.deviceGeneration,
      online: item.online, lastSeenMs: item.lastSeenMs };
  });
  if (deviceConnections !== undefined && (deviceConnections.length > 256 ||
    new Set(deviceConnections.map(item => `${item.deviceId}:${item.deviceGeneration}`)).size !== deviceConnections.length)) {
    throw new Error("Invalid device connection observations");
  }
  return { accountId: row.accountId, localDeviceId: row.localDeviceId,
    localDeviceGeneration: row.localDeviceGeneration, capturedAtMs: row.capturedAtMs,
    available: row.available, partial: row.partial, peers, ...(deviceConnections === undefined ? {} : { deviceConnections }) };
}

export async function getConnectedPeers(binding: ConnectedPeerBinding): Promise<ConnectedPeersSnapshot> {
  assertScopedId(binding.accountId, "Connected expected account");
  assertScopedId(binding.localDeviceId, "Connected expected device");
  assertSafeCount(binding.localDeviceGeneration, "Connected expected device generation", U32_MAX);
  if (binding.localDeviceGeneration === 0) throw new Error("Connected expected generation is zero");
  return parseConnectedPeers(await invoke("get_connected_peers"), binding);
}
