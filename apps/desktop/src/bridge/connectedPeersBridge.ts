import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";
import {
  array, assertBoolean, assertClosedValue, assertOptionalScopedId, assertOptionalString,
  assertSafeCount, assertScopedId, exactKeys, record, U32_MAX,
} from "./scopedValidation";

export const CONNECTED_PEER_PATHS = ["direct", "relayed", "unknown"] as const;
export type ConnectedPeerPath = (typeof CONNECTED_PEER_PATHS)[number];
export const CONNECTED_PEER_KINDS = ["person", "own_device", "mailbox", "push_gateway", "mirror",
  "unknown"] as const;
export type ConnectedPeerKind = (typeof CONNECTED_PEER_KINDS)[number];
export const CONNECTED_PEER_PURPOSES = ["friend", "space_member", "mailbox", "push_gateway", "mirror",
  "bot", "pairing", "friend_request", "join_request", "unknown"] as const;
export type ConnectedPeerPurpose = (typeof CONNECTED_PEER_PURPOSES)[number];
export const CONNECTED_DIRECT_PATHS = ["direct_lan", "direct_internet"] as const;
export type ConnectedDirectPath = (typeof CONNECTED_DIRECT_PATHS)[number];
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
  /** Relay hosts selected by this endpoint's links; a host only, never a scheme or port. */
  relayHosts: string[];
  /** Classes of the selected direct paths; no address or port. */
  directPaths: ConnectedDirectPath[];
  /** First observation of a still-live connection, in Unix milliseconds. */
  connectedSinceMs: number | null;
  /** The local, authenticated purpose tag. */
  purpose: ConnectedPeerPurpose;
  purposeAccountId: string | null;
  purposeDeviceId: string | null;
  purposeDeviceGeneration: number | null;
  purposeSpaceId: string | null;
  purposeSpaceName: string | null;
  purposeDisplayName: string | null;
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
  /** This endpoint's current home relay host, when one is reported. */
  homeRelayHost: string | null;
  /** The account's persisted privacy-mode choice. */
  privateMode: boolean;
  peers: ConnectedPeer[];
  deviceConnections: DeviceConnectionObservation[];
}

/** A relay host is a DNS name only: no scheme, port, path or IP literal. */
function relayHost(value: unknown, field: string): string {
  assertOptionalString(value, field);
  if (value === null || [...value].length === 0 || [...value].length > 253 ||
    !/^[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?$/u.test(value) || value.includes("..") ||
    /^\d{1,3}(?:\.\d{1,3}){3}$/u.test(value)) {
    throw new BridgeValidationError(`${field} is not a host`);
  }
  return value;
}

function peer(value: unknown): ConnectedPeer {
  const row = record(value, "Connected peer");
  exactKeys(row, ["endpointId", "accountId", "deviceId", "deviceGeneration", "isSibling",
    "kind", "mirrorSpaceName", "displayName", "paths", "relayHosts", "directPaths",
    "connectedSinceMs", "purpose", "purposeAccountId", "purposeDeviceId",
    "purposeDeviceGeneration", "purposeSpaceId", "purposeSpaceName", "purposeDisplayName",
    "connectionCount", "rttMs"], "Connected peer");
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
  if (kind !== "mirror" && row.mirrorSpaceName !== null) throw new BridgeValidationError("Incomplete connected mirror");
  if ((kind === "own_device") !== row.isSibling) throw new BridgeValidationError("Invalid sibling kind");
  if (kind === "own_device" && row.accountId !== null) throw new BridgeValidationError("Invalid own device account");
  if (kind === "person" && row.accountId === null) throw new BridgeValidationError("Connected person has no account");
  assertOptionalString(row.displayName, "Connected display name");
  if (row.displayName !== null && [...row.displayName].length > 128) throw new BridgeValidationError("Connected name too long");
  const paths = array(row.paths, "Connected paths").map((path) => {
    assertClosedValue(path, CONNECTED_PEER_PATHS, "Connected path");
    return path;
  });
  if (paths.length === 0 || new Set(paths).size !== paths.length) throw new BridgeValidationError("Invalid connected paths");
  const relayHosts = array(row.relayHosts, "Connected relay hosts").map((host, index) =>
    relayHost(host, `Connected relay host ${index}`));
  if (relayHosts.length > 4 || new Set(relayHosts).size !== relayHosts.length) {
    throw new BridgeValidationError("Invalid connected relay hosts");
  }
  if (relayHosts.length > 0 && !paths.includes("relayed")) throw new BridgeValidationError("Relay host without relayed path");
  const directPaths = array(row.directPaths, "Connected direct paths").map((path) => {
    assertClosedValue(path, CONNECTED_DIRECT_PATHS, "Connected direct path");
    return path;
  });
  if (directPaths.length > 2 || new Set(directPaths).size !== directPaths.length ||
    (directPaths.length > 0 && !paths.includes("direct"))) {
    throw new BridgeValidationError("Invalid connected direct paths");
  }
  if (row.connectedSinceMs !== null) {
    assertSafeCount(row.connectedSinceMs, "Connected since");
    if (row.connectedSinceMs === 0) throw new BridgeValidationError("Connected since is zero");
  }
  assertClosedValue(row.purpose, CONNECTED_PEER_PURPOSES, "Connected purpose");
  assertOptionalScopedId(row.purposeAccountId, "Connected purpose account");
  assertOptionalScopedId(row.purposeDeviceId, "Connected purpose device");
  if (row.purposeDeviceGeneration !== null) {
    assertSafeCount(row.purposeDeviceGeneration, "Connected purpose generation", U32_MAX);
    if (row.purposeDeviceGeneration === 0) throw new BridgeValidationError("Connected purpose generation is zero");
  }
  if ((row.purposeDeviceId === null) !== (row.purposeDeviceGeneration === null)) {
    throw new BridgeValidationError("Incomplete connected purpose device");
  }
  assertOptionalScopedId(row.purposeSpaceId, "Connected purpose Space");
  assertOptionalString(row.purposeSpaceName, "Connected purpose Space name");
  assertOptionalString(row.purposeDisplayName, "Connected purpose member name");
  for (const name of [row.purposeSpaceName, row.purposeDisplayName]) {
    if (name !== null && ([...name].length === 0 || [...name].length > 128)) {
      throw new BridgeValidationError("Connected purpose name is invalid");
    }
  }
  if (row.purpose === "friend" && row.purposeAccountId === null) throw new BridgeValidationError("Friend purpose has no account");
  if (["space_member", "mirror"].includes(row.purpose) && row.purposeSpaceId === null) {
    throw new BridgeValidationError("Space purpose has no Space");
  }
  if (row.purposeDisplayName !== null && row.purposeSpaceId === null) {
    throw new BridgeValidationError("Purpose member without a Space");
  }
  assertSafeCount(row.connectionCount, "Connected count", 1024);
  if (row.connectionCount === 0) throw new BridgeValidationError("Connected endpoint has no connection");
  if (row.rttMs !== null) assertSafeCount(row.rttMs, "Connected round trip", U32_MAX);
  return { endpointId: row.endpointId, accountId: row.accountId, deviceId: row.deviceId,
    deviceGeneration: row.deviceGeneration, isSibling: row.isSibling, kind, mirrorSpaceName: row.mirrorSpaceName,
    displayName: row.displayName, paths, relayHosts, directPaths, connectedSinceMs: row.connectedSinceMs,
    purpose: row.purpose, purposeAccountId: row.purposeAccountId, purposeDeviceId: row.purposeDeviceId,
    purposeDeviceGeneration: row.purposeDeviceGeneration, purposeSpaceId: row.purposeSpaceId,
    purposeSpaceName: row.purposeSpaceName, purposeDisplayName: row.purposeDisplayName,
    connectionCount: row.connectionCount, rttMs: row.rttMs };
}

export function parseConnectedPeers(value: unknown, binding: ConnectedPeerBinding): ConnectedPeersSnapshot {
  const row = record(value, "Connected peers");
  exactKeys(row, ["accountId", "localDeviceId", "localDeviceGeneration", "capturedAtMs",
    "available", "partial", "homeRelayHost", "privateMode", "peers", "deviceConnections"],
  "Connected peers");
  assertScopedId(row.accountId, "Connected local account");
  assertScopedId(row.localDeviceId, "Connected local device");
  assertSafeCount(row.localDeviceGeneration, "Connected local device generation", U32_MAX);
  if (row.localDeviceGeneration === 0) throw new BridgeValidationError("Connected local device generation is zero");
  if (row.accountId !== binding.accountId || row.localDeviceId !== binding.localDeviceId ||
    row.localDeviceGeneration !== binding.localDeviceGeneration) throw new BridgeValidationError("Connected peer reader changed");
  assertSafeCount(row.capturedAtMs, "Connected capture time");
  assertBoolean(row.available, "Connected availability");
  assertBoolean(row.partial, "Connected partial");
  const homeRelayHost = row.homeRelayHost === null ? null : relayHost(row.homeRelayHost, "Connected home relay");
  assertBoolean(row.privateMode, "Connected privacy mode");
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
    available: row.available, partial: row.partial, homeRelayHost, privateMode: row.privateMode,
    peers, deviceConnections };
}

export async function getConnectedPeers(binding: ConnectedPeerBinding): Promise<ConnectedPeersSnapshot> {
  assertScopedId(binding.accountId, "Connected expected account");
  assertScopedId(binding.localDeviceId, "Connected expected device");
  assertSafeCount(binding.localDeviceGeneration, "Connected expected device generation", U32_MAX);
  if (binding.localDeviceGeneration === 0) throw new BridgeValidationError("Connected expected generation is zero");
  return parseConnectedPeers(await invoke("get_connected_peers"), binding);
}
