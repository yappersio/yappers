import { BridgeValidationError } from "./commandErrors";
// "Invites you sent" (test round T69): the targeted invites this account signed in a Space, from
// `scoped_targeted_invites` (`src-tauri/src/state/scoped_targeted_invites.rs`). A page is one
// bounded scan of retained records in id order, not time order; its cursor is opaque and bound to
// the reader. The lifecycle is the invite's current effect and says nothing about its message.

import { invoke } from "@tauri-apps/api/core";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertOptionalScopedId,
  assertOptionalString,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  record,
  U32_MAX,
} from "./scopedValidation";

export const TARGETED_INVITE_LIFECYCLES = [
  "available",
  "used",
  "revoked",
  "expired",
  "unusable",
  "held",
] as const;
export type TargetedInviteLifecycle = (typeof TARGETED_INVITE_LIFECYCLES)[number];

/** The reader a page was read for; an answer for anyone else is refused. */
export interface TargetedInvitesBinding {
  accountId: string;
  localDeviceId: string;
  localDeviceGeneration: number;
  spaceId: string;
}

export interface TargetedInviteRow {
  inviteOperationId: string;
  targetAccountId: string;
  /** Signed by the issuing device's clock, not a trusted time. */
  issuedAtMs: number;
  expiresAtMs: number;
  lifecycle: TargetedInviteLifecycle;
  /** The acceptance that used exactly this invite. */
  acceptedOperationId: string | null;
}

export interface TargetedInvitesPage extends TargetedInvitesBinding {
  /** The local time the lifecycle (expiry included) was judged at. */
  capturedAtMs: number;
  rows: TargetedInviteRow[];
  partial: boolean;
  nextCursor: string | null;
}

const MAX_ROWS = 100;
const MAX_CURSOR_BYTES = 1024;

function cursor(value: unknown): asserts value is string | null {
  assertOptionalString(value, "Targeted invites cursor");
  if (value !== null && (value.length === 0 || new TextEncoder().encode(value).length > MAX_CURSOR_BYTES)) {
    throw new BridgeValidationError("Targeted invites cursor is invalid");
  }
}

function binding(value: TargetedInvitesBinding): void {
  assertScopedId(value.accountId, "Targeted invites account");
  assertScopedId(value.localDeviceId, "Targeted invites device");
  assertScopedId(value.spaceId, "Targeted invites Space");
  assertSafeCount(value.localDeviceGeneration, "Targeted invites device generation", U32_MAX);
  if (value.localDeviceGeneration === 0) throw new BridgeValidationError("Targeted invites generation is zero");
}

function row(value: unknown): TargetedInviteRow {
  const item = record(value, "Targeted invite");
  exactKeys(
    item,
    ["inviteOperationId", "targetAccountId", "issuedAtMs", "expiresAtMs", "lifecycle", "acceptedOperationId"],
    "Targeted invite",
  );
  assertScopedId(item.inviteOperationId, "Targeted invite operation");
  assertScopedId(item.targetAccountId, "Targeted invite target");
  assertSafeCount(item.issuedAtMs, "Targeted invite issue time");
  assertSafeCount(item.expiresAtMs, "Targeted invite expiry");
  assertClosedValue(item.lifecycle, TARGETED_INVITE_LIFECYCLES, "Targeted invite lifecycle");
  assertOptionalScopedId(item.acceptedOperationId, "Targeted invite acceptance");
  if ((item.lifecycle === "used") !== (item.acceptedOperationId !== null)) {
    throw new BridgeValidationError("Targeted invite use and acceptance disagree");
  }
  return {
    inviteOperationId: item.inviteOperationId,
    targetAccountId: item.targetAccountId,
    issuedAtMs: item.issuedAtMs,
    expiresAtMs: item.expiresAtMs,
    lifecycle: item.lifecycle,
    acceptedOperationId: item.acceptedOperationId,
  };
}

export function parseTargetedInvitesPage(
  value: unknown,
  expected: TargetedInvitesBinding,
): TargetedInvitesPage {
  binding(expected);
  const page = record(value, "Targeted invites");
  exactKeys(
    page,
    ["accountId", "localDeviceId", "localDeviceGeneration", "spaceId", "capturedAtMs", "rows", "partial",
      "nextCursor"],
    "Targeted invites",
  );
  if (
    page.accountId !== expected.accountId ||
    page.localDeviceId !== expected.localDeviceId ||
    page.localDeviceGeneration !== expected.localDeviceGeneration ||
    page.spaceId !== expected.spaceId
  ) {
    throw new BridgeValidationError("Targeted invites reader changed");
  }
  assertSafeCount(page.capturedAtMs, "Targeted invites capture time");
  assertBoolean(page.partial, "Targeted invites partial");
  cursor(page.nextCursor);
  if (page.nextCursor !== null && !page.partial) throw new BridgeValidationError("Targeted invites continue but are complete");
  const values = array(page.rows, "Targeted invites rows");
  if (values.length > MAX_ROWS) throw new BridgeValidationError("Too many targeted invites");
  const rows = values.map(row);
  if (new Set(rows.map((item) => item.inviteOperationId)).size !== rows.length) {
    throw new BridgeValidationError("Duplicate targeted invite");
  }
  return {
    ...expected,
    capturedAtMs: page.capturedAtMs,
    rows,
    partial: page.partial,
    nextCursor: page.nextCursor,
  };
}

export async function scopedTargetedInvites(
  expected: TargetedInvitesBinding,
  after: string | null = null,
): Promise<TargetedInvitesPage> {
  binding(expected);
  cursor(after);
  return parseTargetedInvitesPage(
    await invoke("scoped_targeted_invites", { spaceId: expected.spaceId, cursor: after }),
    expected,
  );
}
