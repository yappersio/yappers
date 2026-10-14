import { BridgeValidationError } from "./commandErrors";
// Multi-device DM history sync (`get_dm_history_sync_status` in `src-tauri/src/commands.rs`, its
// state and event in `src-tauri/src/state/dm_history_status.rs`, the runtime in
// `crates/hub-app/src/dm_history/runtime.rs`): how far this device has pulled the DM history of
// each of the account's other devices.
//
// A peer is one other device of the same account. `cursor` is how far this device has pulled
// that device's history log and `head` how far the log reaches, as of the last exchange; both
// are decimal strings of a `u64`, equal once everything is pulled. `syncing` is true while an
// attempt with that device runs (also for the brief runs a new message triggers), and `error`
// the fixed code of its last failed attempt. `running` is false while no account network runs,
// with no peers and no `routeError`.
//
// The status is read once and then follows `dm-history-sync-changed`, which carries the same
// shape. A malformed event payload is dropped, never handed on.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import {
  array,
  assertBoolean,
  assertNonEmptyString,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  record,
  U32_MAX,
} from "./scopedValidation";

export const DM_HISTORY_SYNC_CHANGED_EVENT = "dm-history-sync-changed";

/** All possible siblings under the unchanged 32-entry manifest wire bound. */
export const MAX_DM_HISTORY_PEERS = 31;

export interface DmHistoryPeerSyncStatus {
  deviceId: string;
  deviceGeneration: number;
  cursor: string;
  head: string;
  syncing: boolean;
  error: string | null;
}

export interface DmHistorySyncStatus {
  accountId: string | null;
  sessionId: number;
  running: boolean;
  peers: DmHistoryPeerSyncStatus[];
  routeError: string | null;
}

/** A log position the backend writes as a decimal string (`u64::to_string`). */
const POSITION_PATTERN = /^(?:0|[1-9][0-9]*)$/u;
const U64_MAX = 18_446_744_073_709_551_615n;

function assertPosition(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string" || !POSITION_PATTERN.test(value) || BigInt(value) > U64_MAX) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function parsePeer(value: unknown, context: string): DmHistoryPeerSyncStatus {
  const peer = record(value, context);
  exactKeys(peer, ["deviceId", "deviceGeneration", "cursor", "head", "syncing", "error"], context);
  assertScopedId(peer.deviceId, `${context} deviceId`);
  assertSafeCount(peer.deviceGeneration, `${context} deviceGeneration`, U32_MAX);
  assertPosition(peer.cursor, `${context} cursor`);
  assertPosition(peer.head, `${context} head`);
  assertBoolean(peer.syncing, `${context} syncing`);
  if (peer.error !== null) assertNonEmptyString(peer.error, `${context} error`);
  return {
    deviceId: peer.deviceId,
    deviceGeneration: peer.deviceGeneration,
    cursor: peer.cursor,
    head: peer.head,
    syncing: peer.syncing,
    error: peer.error,
  };
}

export function parseDmHistorySyncStatus(value: unknown): DmHistorySyncStatus {
  const context = "DM history sync status";
  const status = record(value, context);
  exactKeys(status, ["accountId", "sessionId", "running", "peers", "routeError"], context);
  if (status.accountId !== null) assertScopedId(status.accountId, `${context} accountId`);
  assertSafeCount(status.sessionId, `${context} sessionId`);
  assertBoolean(status.running, `${context} running`);
  const peers = array(status.peers, `${context} peers`).map((peer) =>
    parsePeer(peer, `${context} peer`),
  );
  if (peers.length > MAX_DM_HISTORY_PEERS) throw new BridgeValidationError(`${context} peers are invalid`);
  if (status.routeError !== null) assertNonEmptyString(status.routeError, `${context} routeError`);
  if (!status.running && (peers.length > 0 || status.routeError !== null)) {
    throw new BridgeValidationError(`${context} is invalid`);
  }
  return {
    accountId: status.accountId,
    sessionId: status.sessionId,
    running: status.running,
    peers,
    routeError: status.routeError,
  };
}

export async function getDmHistorySyncStatus(): Promise<DmHistorySyncStatus> {
  return invoke<unknown>("get_dm_history_sync_status").then(parseDmHistorySyncStatus);
}

/** Hands on every well-formed `dm-history-sync-changed` event. */
export function listenForDmHistorySyncStatus(
  onStatus: (status: DmHistorySyncStatus) => void,
): Promise<UnlistenFn> {
  return listen<unknown>(DM_HISTORY_SYNC_CHANGED_EVENT, (event) => {
    let parsed: DmHistorySyncStatus;
    try {
      parsed = parseDmHistorySyncStatus(event.payload);
    } catch {
      return;
    }
    onStatus(parsed);
  });
}
