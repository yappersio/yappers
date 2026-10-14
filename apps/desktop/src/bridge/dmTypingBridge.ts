import { BridgeValidationError } from "./commandErrors";
// Live direct-message typing (`send_dm_typing` in `src-tauri/src/commands.rs`, its state in
// `src-tauri/src/state/dm_typing.rs`, the rules in `crates/hub-app/src/dm_typing.rs`).
//
// Sending: `sendDmTyping(peer, true)` on input, at most every few seconds -- the backend answers
// `coalesced` and writes nothing to a start inside three seconds of the last signal -- and
// `false` on send, blur or clear. A signal needs a live connection to the friend and never
// queues or dials; `no_live_connection` says it went nowhere. The friend's device shows a signal
// six seconds after its last start.
//
// Receiving: one `dm-typing-changed` event per change of whether a friend appears to type, and
// a `reset` event each time the account, session, network or typing owner changes, which empties
// every typer. An event names the binding it belongs to; a screen discards one whose binding is
// not the current one. A malformed event payload is dropped, never handed on.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import {
  assertBoolean,
  assertClosedValue,
  assertScopedId,
  exactKeys,
  record,
} from "./scopedValidation";

export const DM_TYPING_CHANGED_EVENT = "dm-typing-changed";

export const DM_TYPING_OUTCOMES = ["written", "coalesced", "no_live_connection"] as const;

export type DmTypingOutcome = (typeof DM_TYPING_OUTCOMES)[number];

export interface DmTypingResponse {
  accountId: string;
  sessionId: string;
  networkGeneration: string;
  outcome: DmTypingOutcome;
}

export interface DmTypingChanged {
  accountId: string | null;
  sessionId: string;
  networkGeneration: string;
  typingGeneration: string | null;
  peerAccountId: string | null;
  active: boolean;
  reset: boolean;
}

/** A counter the backend writes as a decimal string (`u64::to_string`). */
const COUNTER_PATTERN = /^(?:0|[1-9][0-9]*)$/u;
const U64_MAX = 18_446_744_073_709_551_615n;

function assertCounter(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string" || !COUNTER_PATTERN.test(value) || BigInt(value) > U64_MAX) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function parseDmTypingResponse(value: unknown): DmTypingResponse {
  const context = "DM typing response";
  const response = record(value, context);
  exactKeys(response, ["accountId", "sessionId", "networkGeneration", "outcome"], context);
  assertScopedId(response.accountId, `${context} accountId`);
  assertCounter(response.sessionId, `${context} sessionId`);
  assertCounter(response.networkGeneration, `${context} networkGeneration`);
  assertClosedValue(response.outcome, DM_TYPING_OUTCOMES, `${context} outcome`);
  return {
    accountId: response.accountId,
    sessionId: response.sessionId,
    networkGeneration: response.networkGeneration,
    outcome: response.outcome,
  };
}

export function parseDmTypingChanged(value: unknown): DmTypingChanged {
  const context = "DM typing event";
  const event = record(value, context);
  exactKeys(
    event,
    [
      "accountId",
      "sessionId",
      "networkGeneration",
      "typingGeneration",
      "peerAccountId",
      "active",
      "reset",
    ],
    context,
  );
  if (event.accountId !== null) assertScopedId(event.accountId, `${context} accountId`);
  assertCounter(event.sessionId, `${context} sessionId`);
  assertCounter(event.networkGeneration, `${context} networkGeneration`);
  if (event.typingGeneration !== null) {
    assertCounter(event.typingGeneration, `${context} typingGeneration`);
  }
  if (event.peerAccountId !== null) assertScopedId(event.peerAccountId, `${context} peerAccountId`);
  assertBoolean(event.active, `${context} active`);
  assertBoolean(event.reset, `${context} reset`);
  // A typing owner exists only for an account. A reset names nobody and ends everyone; a change
  // names the friend and the owner it came from.
  if (event.accountId === null && event.typingGeneration !== null) {
    throw new BridgeValidationError(`${context} typingGeneration is invalid`);
  }
  if (event.reset) {
    if (event.peerAccountId !== null || event.active) {
      throw new BridgeValidationError(`${context} reset is invalid`);
    }
  } else if (
    event.accountId === null ||
    event.typingGeneration === null ||
    event.peerAccountId === null
  ) {
    throw new BridgeValidationError(`${context} binding is invalid`);
  }
  return {
    accountId: event.accountId,
    sessionId: event.sessionId,
    networkGeneration: event.networkGeneration,
    typingGeneration: event.typingGeneration,
    peerAccountId: event.peerAccountId,
    active: event.active,
    reset: event.reset,
  };
}

/**
 * Tells the friend this device types (`true`) or stopped (`false`). Live-only: a missing
 * connection never queues or dials.
 */
export async function sendDmTyping(
  peerAccountId: string,
  active: boolean,
): Promise<DmTypingResponse> {
  assertScopedId(peerAccountId, "peerAccountId");
  assertBoolean(active, "active");
  return invoke<unknown>("send_dm_typing", { peerAccountId, active }).then(parseDmTypingResponse);
}

/** Hands on every well-formed `dm-typing-changed` event. */
export function listenForDmTyping(onChanged: (event: DmTypingChanged) => void): Promise<UnlistenFn> {
  return listen<unknown>(DM_TYPING_CHANGED_EVENT, (event) => {
    let parsed: DmTypingChanged;
    try {
      parsed = parseDmTypingChanged(event.payload);
    } catch {
      return;
    }
    onChanged(parsed);
  });
}
