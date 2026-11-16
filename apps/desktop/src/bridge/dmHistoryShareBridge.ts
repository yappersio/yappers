// #182: asking a friend for the shared DM history of one conversation.
//
// One row per contact on each side. `outgoing` is this device's ask: asked, getting, done,
// ended or expired, with how many messages arrived and the friend's own estimate. `incoming`
// is a friend's ask of this device: pending, approved, sending, sent or stopped; a declined
// row is reported as null, because a decline never reaches the requester.
//
// Everything here is text-only metadata. No message body, file key or grant ever crosses this
// bridge; the host keeps the grant and the transfer.

import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import {
  array,
  assertSafeCount,
  assertScopedId,
  assertShortId,
  exactKeys,
  record,
} from "./scopedValidation";

export const HISTORY_SHARE_OUTGOING_STATES = [
  "asked",
  "getting",
  "done",
  "ended",
  "expired",
] as const;
export type DmHistoryShareOutgoingState = (typeof HISTORY_SHARE_OUTGOING_STATES)[number];

export const HISTORY_SHARE_INCOMING_STATES = [
  "pending",
  "approved",
  "sending",
  "sent",
  "stopped",
] as const;
export type DmHistoryShareIncomingState = (typeof HISTORY_SHARE_INCOMING_STATES)[number];

export interface DmHistoryShareOutgoing {
  requestId: string;
  days: number;
  state: DmHistoryShareOutgoingState;
  askedAtMs: number;
  expiresAtMs: number;
  imported: number;
  estimate: number | null;
}

export interface DmHistoryShareIncoming {
  peerAccountId: string;
  requestId: string;
  days: number;
  state: DmHistoryShareIncomingState;
  receivedAtMs: number;
  expiresAtMs: number;
  deviceAddedAtMs: number | null;
}

export interface DmHistoryShareState {
  outgoing: DmHistoryShareOutgoing | null;
  incoming: DmHistoryShareIncoming | null;
}

/** The most days a share range may cover (`DM_HISTORY_SHARE_MAX_DAYS`). */
export const HISTORY_SHARE_MAX_DAYS = 3_650;

function assertTimestamp(value: unknown, field: string): asserts value is number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function closed<Value extends string>(
  value: unknown,
  values: readonly Value[],
  field: string,
): Value {
  if (typeof value !== "string" || !(values as readonly string[]).includes(value)) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  return value as Value;
}

export function parseDmHistoryShareOutgoing(value: unknown, context = "history share state"): DmHistoryShareOutgoing {
  const row = record(value, context);
  exactKeys(
    row,
    ["requestId", "days", "state", "askedAtMs", "expiresAtMs", "imported", "estimate"],
    context,
  );
  assertShortId(row.requestId, `${context} requestId`);
  assertSafeCount(row.days, `${context} days`, HISTORY_SHARE_MAX_DAYS);
  const state = closed(row.state, HISTORY_SHARE_OUTGOING_STATES, `${context} state`);
  assertTimestamp(row.askedAtMs, `${context} askedAtMs`);
  assertTimestamp(row.expiresAtMs, `${context} expiresAtMs`);
  assertSafeCount(row.imported, `${context} imported`, 0xffff_ffff);
  if (row.estimate !== null) {
    assertSafeCount(row.estimate, `${context} estimate`, 0xffff_ffff);
  }
  return {
    requestId: row.requestId,
    days: row.days,
    state,
    askedAtMs: row.askedAtMs,
    expiresAtMs: row.expiresAtMs,
    imported: row.imported,
    estimate: row.estimate,
  };
}

export function parseDmHistoryShareIncoming(value: unknown, context = "history share state"): DmHistoryShareIncoming {
  const row = record(value, context);
  exactKeys(
    row,
    [
      "peerAccountId",
      "requestId",
      "days",
      "state",
      "receivedAtMs",
      "expiresAtMs",
      "deviceAddedAtMs",
    ],
    context,
  );
  assertScopedId(row.peerAccountId, `${context} peerAccountId`);
  assertShortId(row.requestId, `${context} requestId`);
  assertSafeCount(row.days, `${context} days`, HISTORY_SHARE_MAX_DAYS);
  const state = closed(row.state, HISTORY_SHARE_INCOMING_STATES, `${context} state`);
  assertTimestamp(row.receivedAtMs, `${context} receivedAtMs`);
  assertTimestamp(row.expiresAtMs, `${context} expiresAtMs`);
  if (row.deviceAddedAtMs !== null) {
    assertTimestamp(row.deviceAddedAtMs, `${context} deviceAddedAtMs`);
  }
  return {
    peerAccountId: row.peerAccountId,
    requestId: row.requestId,
    days: row.days,
    state,
    receivedAtMs: row.receivedAtMs,
    expiresAtMs: row.expiresAtMs,
    deviceAddedAtMs: row.deviceAddedAtMs,
  };
}

export function parseDmHistoryShareState(value: unknown): DmHistoryShareState {
  const context = "history share state";
  const state = record(value, context);
  exactKeys(state, ["outgoing", "incoming"], context);
  return {
    outgoing:
      state.outgoing === null
        ? null
        : parseDmHistoryShareOutgoing(state.outgoing, `${context} outgoing`),
    incoming:
      state.incoming === null
        ? null
        : parseDmHistoryShareIncoming(state.incoming, `${context} incoming`),
  };
}

/** One pending friend request, as the bell lists it. */
export function parseDmHistorySharePending(value: unknown): DmHistoryShareIncoming[] {
  const context = "history share pending";
  return array(value, context).map((row, index) =>
    parseDmHistoryShareIncoming(row, `${context} ${index}`),
  );
}

export async function readDmHistoryShareState(peerAccountId: string): Promise<DmHistoryShareState> {
  return invoke<unknown>("dm_history_share_state", { peerAccountId }).then(parseDmHistoryShareState);
}

export async function askDmHistoryShare(
  peerAccountId: string,
  days: number,
): Promise<DmHistoryShareOutgoing> {
  if (!Number.isSafeInteger(days) || days < 0 || days > HISTORY_SHARE_MAX_DAYS) {
    throw new BridgeValidationError("history share days is invalid");
  }
  return invoke<unknown>("dm_history_share_ask", { peerAccountId, days }).then((row) =>
    parseDmHistoryShareOutgoing(row, "history share ask"),
  );
}

export function cancelDmHistoryShare(peerAccountId: string): Promise<null> {
  return invoke<null>("dm_history_share_cancel", { peerAccountId });
}

export async function readDmHistorySharePending(): Promise<DmHistoryShareIncoming[]> {
  return invoke<unknown>("dm_history_share_pending").then(parseDmHistorySharePending);
}

export async function approveDmHistoryShare(
  peerAccountId: string,
  requestId: string,
): Promise<DmHistoryShareIncoming> {
  assertShortId(requestId, "history share requestId");
  return invoke<unknown>("dm_history_share_approve", { peerAccountId, requestId }).then((row) =>
    parseDmHistoryShareIncoming(row, "history share approve"),
  );
}

export function declineDmHistoryShare(peerAccountId: string, requestId: string): Promise<null> {
  assertShortId(requestId, "history share requestId");
  return invoke<null>("dm_history_share_decline", { peerAccountId, requestId });
}

export async function stopDmHistoryShare(peerAccountId: string): Promise<DmHistoryShareIncoming> {
  return invoke<unknown>("dm_history_share_stop", { peerAccountId }).then((row) =>
    parseDmHistoryShareIncoming(row, "history share stop"),
  );
}
