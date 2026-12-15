import { BridgeValidationError } from "./commandErrors";
// The messages this device's user sent that are not committed yet (FE-02):
// `pending_sends_put` keeps a send's intent sealed on this device before the
// message is queued, `pending_sends_list` gives the ready account's kept intents
// back in order after a restart, and `pending_sends_mark`/`pending_sends_discard`
// record a failure, a retry or a discard. The send that commits the message
// names the same request id (`scoped_send_message`, `send_direct_message`), and
// its commit drops the kept row; see `src-tauri/src/state/pending_sends.rs`.

import { invoke } from "@tauri-apps/api/core";

import { array, assertNonEmptyString, exactKeys, record } from "./scopedValidation";

/** A send request id: 16 random bytes, lowercase hex. */
const SEND_REQUEST_ID_PATTERN = /^[0-9a-f]{32}$/u;

export interface PendingSendRecord {
  requestId: string;
  /** The app's own description of the send (`state/sendIntents.ts`). */
  intent: string;
  state: "queued" | "failed";
  errorCode: string | null;
  createdAtMs: number;
}

export function isSendRequestId(value: unknown): value is string {
  return typeof value === "string" && SEND_REQUEST_ID_PATTERN.test(value) && !/^0+$/u.test(value);
}

function assertSendRequestId(value: unknown): asserts value is string {
  if (!isSendRequestId(value)) throw new BridgeValidationError("requestId is invalid");
}

/** A fresh send request id from the platform's random source. */
export function newSendRequestId(): string {
  const bytes = new Uint8Array(16);
  do crypto.getRandomValues(bytes);
  while (bytes.every((byte) => byte === 0));
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

export async function putPendingSend(requestId: string, intent: string): Promise<void> {
  assertSendRequestId(requestId);
  assertNonEmptyString(intent, "intent");
  await invoke<unknown>("pending_sends_put", { requestId, intent });
}

function parsePendingSendRecord(value: unknown): PendingSendRecord {
  const row = record(value, "Pending send");
  exactKeys(row, ["requestId", "intent", "state", "errorCode", "createdAtMs"], "Pending send");
  assertSendRequestId(row.requestId);
  // An unopened seal has no plaintext, but its ID is still recoverable.
  if (row.intent !== "" || row.state !== "failed" || row.errorCode !== "send_unreadable") {
    assertNonEmptyString(row.intent, "Pending send intent");
  }
  if (row.state !== "queued" && row.state !== "failed") throw new BridgeValidationError("Pending send state is invalid");
  if (row.errorCode !== null && typeof row.errorCode !== "string") {
    throw new BridgeValidationError("Pending send errorCode is invalid");
  }
  if (typeof row.createdAtMs !== "number" || !Number.isSafeInteger(row.createdAtMs) || row.createdAtMs < 0) {
    throw new BridgeValidationError("Pending send createdAtMs is invalid");
  }
  return {
    requestId: row.requestId,
    intent: row.intent,
    state: row.state,
    errorCode: row.errorCode,
    createdAtMs: row.createdAtMs,
  };
}

/** The ready account's unsent messages on this device, in the order they were written. */
export async function listPendingSends(): Promise<PendingSendRecord[]> {
  const value = await invoke<unknown>("pending_sends_list");
  return array(value, "Pending sends").map(parsePendingSendRecord);
}

export async function markPendingSend(
  requestId: string,
  failed: boolean,
  errorCode: string | null,
): Promise<boolean> {
  assertSendRequestId(requestId);
  return (await invoke<unknown>("pending_sends_mark", { requestId, failed, errorCode })) === true;
}

export async function discardPendingSend(requestId: string): Promise<boolean> {
  assertSendRequestId(requestId);
  return (await invoke<unknown>("pending_sends_discard", { requestId })) === true;
}
