import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";
import {
  array, assertBoolean, assertClosedValue, assertOptionalScopedId, assertOptionalString,
  assertSafeCount, assertScopedId, exactKeys, record, U32_MAX,
} from "./scopedValidation";

export const CONNECTED_PEER_PATHS = ["direct", "relayed", "unknown"] as const;
export type ConnectedPeerPath = (typeof CONNECTED_PEER_PATHS)[number];
export const CONNECTED_PEER_KINDS = ["person", "own_device", "mailbox", "push_gateway", "mirror",
  "other_server"] as const;
export type ConnectedPeerKind = (typeof CONNECTED_PEER_KINDS)[number];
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
  kind: ConnectedPeerKind;
  /** The Space whose current presence names this peer as a mirror; only for `mirror`. */
  mirrorSpaceName: string | null;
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
  deviceConnections: DeviceConnectionObservation[];
}

function peer(value: unknown): ConnectedPeer {
  const row = record(value, "Connected peer");
  exactKeys(row, ["endpointId", "accountId", "deviceId", "deviceGeneration", "isSibling",
    "kind", "mirrorSpaceName", "displayName", "paths", "connectionCount", "rttMs"], "Connected peer");
  assertScopedId(row.endpointId, "Connected endpointId");
  assertOptionalScopedId(row.accountId, "Connected accountId");
  assertOptionalScopedId(row.deviceId, "Connected deviceId");
  if (row.deviceGeneration !== null) assertSafeCount(row.deviceGeneration, "Connected device generation", U32_MAX);
  if (row.deviceGeneration === 0) throw new BridgeValidationError("Connected device generation is zero");
  if ((row.deviceId === null) !== (row.deviceGeneration === null)) throw new BridgeValidationError("Incomplete connected device binding");
  assertBoolean(row.isSibling, "Connected sibling");
  assertClosedValue(row.kind, CONNECTED_PEER_KINDS, "Connected peer kind");
  const kind = row.kind;
  assertOptionalString(row.mirrorSpaceName, "Connected mirror Space");
  if (row.mirrorSpaceName !== null && ([...row.mirrorSpaceName].length === 0 || [...row.mirrorSpaceName].length > 128)) {
    throw new BridgeValidationError("Invalid connected mirror Space");
  }
  if ((kind === "mirror") !== (row.mirrorSpaceName !== null)) throw new BridgeValidationError("Incomplete connected mirror");
  if ((kind === "own_device") !== row.isSibling) throw new BridgeValidationError("Invalid sibling kind");
  if (kind === "own_device" && row.accountId !== null) throw new BridgeValidationError("Invalid own device account");
  if (kind === "person" && row.accountId === null) throw new BridgeValidationError("Connected person has no account");
  if (["mailbox", "push_gateway", "other_server"].includes(kind) && row.accountId !== null) {
    throw new BridgeValidationError("Connected server has an account");
  }
  assertOptionalString(row.displayName, "Connected display name");
  if (row.displayName !== null && [...row.displayName].length > 128) throw new BridgeValidationError("Connected name too long");
  const paths = array(row.paths, "Connected paths").map((path) => {
    assertClosedValue(path, CONNECTED_PEER_PATHS, "Connected path");
    return path;
  });
  if (paths.length === 0 || new Set(paths).size !== paths.length) throw new BridgeValidationError("Invalid connected paths");
  assertSafeCount(row.connectionCount, "Connected count", 1024);
  if (row.connectionCount === 0) throw new BridgeValidationError("Connected endpoint has no connection");
  if (row.rttMs !== null) assertSafeCount(row.rttMs, "Connected round trip", U32_MAX);
  return { endpointId: row.endpointId, accountId: row.accountId, deviceId: row.deviceId,
    deviceGeneration: row.deviceGeneration, isSibling: row.isSibling, kind, mirrorSpaceName: row.mirrorSpaceName,
    displayName: row.displayName, paths, connectionCount: row.connectionCount, rttMs: row.rttMs };
}

export function parseConnectedPeers(value: unknown, binding: ConnectedPeerBinding): ConnectedPeersSnapshot {
  const row = record(value, "Connected peers");
  exactKeys(row, ["accountId", "localDeviceId", "localDeviceGeneration", "capturedAtMs",
    "available", "partial", "peers", "deviceConnections"], "Connected peers");
  assertScopedId(row.accountId, "Connected local account");
  assertScopedId(row.localDeviceId, "Connected local device");
  assertSafeCount(row.localDeviceGeneration, "Connected local device generation", U32_MAX);
  if (row.localDeviceGeneration === 0) throw new BridgeValidationError("Connected local device generation is zero");
  if (row.accountId !== binding.accountId || row.localDeviceId !== binding.localDeviceId ||
    row.localDeviceGeneration !== binding.localDeviceGeneration) throw new BridgeValidationError("Connected peer reader changed");
  assertSafeCount(row.capturedAtMs, "Connected capture time");
  assertBoolean(row.available, "Connected availability");
  assertBoolean(row.partial, "Connected partial");
  const peers = array(row.peers, "Connected peer rows").map(peer);
  if (peers.length > 1024 || new Set(peers.map((item) => item.endpointId)).size !== peers.length ||
    (!row.available && peers.length !== 0)) throw new BridgeValidationError("Invalid connected peer inventory");
  if (peers.some((item) => item.isSibling && (item.accountId !== row.accountId || item.deviceId === null))) {
    throw new BridgeValidationError("Invalid sibling identity");
  }
  const deviceConnections = array(row.deviceConnections, "Device connection observations").map((value) => {
    const item = record(value, "Device connection observation");
    exactKeys(item, ["deviceId", "deviceGeneration", "online", "lastSeenMs"], "Device connection observation");
    assertScopedId(item.deviceId, "Observed device");
    assertSafeCount(item.deviceGeneration, "Observed generation", U32_MAX);
    if (item.deviceGeneration === 0) throw new BridgeValidationError("Observed generation is zero");
    if (item.online !== null) assertBoolean(item.online, "Observed online");
    if (item.lastSeenMs !== null) assertSafeCount(item.lastSeenMs, "Observed last seen");
    return { deviceId: item.deviceId, deviceGeneration: item.deviceGeneration,
      online: item.online, lastSeenMs: item.lastSeenMs };
  });
  if (deviceConnections.length > 256 ||
    new Set(deviceConnections.map(item => `${item.deviceId}:${item.deviceGeneration}`)).size !== deviceConnections.length) {
    throw new BridgeValidationError("Invalid device connection observations");
  }
  return { accountId: row.accountId, localDeviceId: row.localDeviceId,
    localDeviceGeneration: row.localDeviceGeneration, capturedAtMs: row.capturedAtMs,
    available: row.available, partial: row.partial, peers, deviceConnections };
}

export async function getConnectedPeers(binding: ConnectedPeerBinding): Promise<ConnectedPeersSnapshot> {
  assertScopedId(binding.accountId, "Connected expected account");
  assertScopedId(binding.localDeviceId, "Connected expected device");
  assertSafeCount(binding.localDeviceGeneration, "Connected expected device generation", U32_MAX);
  if (binding.localDeviceGeneration === 0) throw new BridgeValidationError("Connected expected generation is zero");
  return parseConnectedPeers(await invoke("get_connected_peers"), binding);
}
