import type {
  AppSnapshot, AccountBackupResponse, ApprovedPairingResponse, PacketDeliveryResponse,
  DeviceRevokeResponse, DevicesRemoveResponse,
} from "./backend";
import { BridgeValidationError } from "./commandErrors";
import { parseNativeSessionBinding, assertNativeCounter } from "./sessionBinding";
import {
  array, assertBoolean, assertClosedValue, assertGeneration, assertOptionalScopedId,
  assertOptionalString, assertSafeCount, assertScopedId, assertShortId, assertNonEmptyString,
  exactKeys, record,
} from "./scopedValidation";
import { parseContact, parseContactProfile } from "./contactDto";

export const ACCOUNT_RESTORE_REASONS = [
  "mailbox_unavailable", "history_not_found", "unsupported", "invalid_history",
  "discovery_unavailable", "activation_failed", "device_limit",
] as const;

const READY_ACCOUNT_KEYS = ["state", "accountId", "deviceId", "deviceGeneration", "profile",
  "friendInvite", "contacts", "devices", "isAdmin", "backupPending", "pairingApproval",
  "pairingInvitation"];
const RECOVERY_ACCOUNT_KEYS = ["state", "accountId", "deviceId", "deviceGeneration",
  "backupPending"];
const DEVICE_KEYS = ["deviceId", "deviceGeneration", "status", "isLocal", "irohEndpointId", "name",
  "platform", "addedAtMs", "lastActiveAtMs", "unused", "unseenSinceRestore", "inactive"];
/** Each pairing state's fields besides `state` and `session_id`. */
const PAIRING_FIELDS = {
  waiting: ["pairing_code", "short_code", "expires_at_ms", "replaced_previous_session"],
  comparing: ["words", "approver_account_id", "approver_display_name", "expires_at_ms",
    "confirmed"],
  connecting: [],
  catching_up: [],
  installing: [],
  cancelling: [],
  recovery: ["history_unavailable", "bootstrap_pending", "reason"],
  discard_required: ["discard_started", "reason"],
  failed: ["reason"],
} as const;
const PAIRING_STATES = Object.keys(PAIRING_FIELDS) as (keyof typeof PAIRING_FIELDS)[];

/** `keys`, and `optional` when native sent it: it leaves that field out when it has none. */
function withOptional(
  value: Record<string, unknown>,
  keys: readonly string[],
  optional: string,
): readonly string[] {
  return Object.hasOwn(value, optional) ? [...keys, optional] : keys;
}

function validateRestoreSnapshot(snapshot: AppSnapshot): AppSnapshot {
  // Native leaves both restore fields out (`skip_serializing_if`) while no restore runs.
  if (snapshot.account.state === "ready" && snapshot.account.mailboxRecovery != null) {
    const mailbox = record(snapshot.account.mailboxRecovery, "Mailbox recovery");
    exactKeys(mailbox, ["retrying", "reason"], "Mailbox recovery");
    assertBoolean(mailbox.retrying, "Mailbox recovery retry ownership");
    if (mailbox.reason !== null)
      assertClosedValue(mailbox.reason, ACCOUNT_RESTORE_REASONS, "Mailbox recovery reason");
  }
  if (snapshot.account.state !== "recovery_required" || snapshot.account.restoreStatus == null)
    return snapshot;
  const status = record(snapshot.account.restoreStatus, "Account restore status");
  exactKeys(status, withOptional(status, ["phase", "reason", "retrying", "binding"], "startEmpty"),
    "Account restore status");
  assertClosedValue(
    status.phase,
    ["pending", "fetching_history", "authorizing_device", "activating", "incomplete"] as const,
    "Restore phase",
  );
  if (status.reason !== null)
    assertClosedValue(
      status.reason,
      ACCOUNT_RESTORE_REASONS,
      "Restore reason",
    );
  assertBoolean(status.retrying, "Restore retry ownership");
  if (Object.hasOwn(status, "startEmpty")) assertBoolean(status.startEmpty, "Restore start empty");
  const binding = record(status.binding, "Restore binding");
  exactKeys(
    binding,
    [
      "accountId",
      "localDeviceId",
      "localDeviceGeneration",
      "sessionId",
      "networkGeneration",
      "attemptGeneration",
    ],
    "Restore binding",
  );
  const { attemptGeneration, ...native } = binding;
  const parsed = parseNativeSessionBinding(native);
  if (parsed.accountId === "0".repeat(64) || parsed.localDeviceId === "0".repeat(64))
    throw new BridgeValidationError("Restore identity is zero");
  assertNativeCounter(attemptGeneration, "Restore attempt generation", true);
  if (
    parsed.accountId !== snapshot.account.accountId ||
    parsed.localDeviceId !== snapshot.account.deviceId ||
    parsed.localDeviceGeneration !== snapshot.account.deviceGeneration
  )
    throw new BridgeValidationError("Restore account binding changed");
  return snapshot;
}

export function parseAppSnapshot(value: unknown): AppSnapshot {
  const snapshot = record(value, "App snapshot");
  exactKeys(snapshot, ["revision", "backend", "account"], "App snapshot");
  assertSafeCount(snapshot.revision, "Snapshot revision");
  parseBackend(snapshot.backend);
  const account = record(snapshot.account, "Snapshot account");
  assertClosedValue(account.state,
    ["uninitialized", "ready", "recovery_required"], "Account state");
  if (account.state === "uninitialized") {
    exactKeys(account, ["state", "pairing"], "Snapshot account");
    if (account.pairing !== null) parsePairing(account.pairing);
    return snapshot as unknown as AppSnapshot;
  }
  const ready = account.state === "ready";
  const keys = ready
    ? withOptional(
        account,
        withOptional(account, READY_ACCOUNT_KEYS, "mailboxRecovery"),
        "restoredAtMs",
      )
    : withOptional(account, RECOVERY_ACCOUNT_KEYS, "restoreStatus");
  exactKeys(account, keys, "Snapshot account");
  assertBoolean(account.backupPending, "Backup pending");
  if (!ready && account.accountId === null) {
    if (account.deviceId !== null || account.deviceGeneration !== null)
      throw new BridgeValidationError("Partial recovery identity");
  } else {
    assertScopedId(account.accountId, "Account id");
    assertScopedId(account.deviceId, "Device id");
    assertGeneration(account.deviceGeneration, "Device generation");
  }
  if (ready) {
    if (account.profile !== null) {
      assertSafeCount(parseContactProfile(account.profile).revision, "Profile revision");
    }
    assertOptionalString(account.friendInvite, "Friend invite");
    array(account.contacts, "Contacts").forEach(parseContact);
    assertBoolean(account.isAdmin, "Account admin");
    parseDevices(account.devices);
    if (account.pairingApproval != null) parsePairingApproval(account.pairingApproval);
    if (account.restoredAtMs != null) assertSafeCount(account.restoredAtMs, "Restore time");
    if (account.pairingInvitation != null) parsePairingInvitation(account.pairingInvitation);
  }
  return validateRestoreSnapshot(snapshot as unknown as AppSnapshot);
}

function parseBackend(value: unknown): void {
  const backend = record(value, "Snapshot backend");
  exactKeys(backend, ["storeOpen", "schemaVersion", "supportedSchemaVersion",
    "contentStorageDegraded", "network"], "Snapshot backend");
  for (const key of ["storeOpen", "contentStorageDegraded"]) assertBoolean(backend[key], key);
  for (const key of ["schemaVersion", "supportedSchemaVersion"]) {
    assertSafeCount(backend[key], key);
  }
  const network = record(backend.network, "Snapshot network");
  exactKeys(network, ["state"], "Snapshot network");
  assertClosedValue(network.state,
    ["unconfigured", "waiting_for_account", "starting", "ready", "error", "stopped"],
    "Network state");
}

function parsePairing(value: unknown): void {
  const pairing = record(value, "Pairing");
  const state = pairing.state;
  assertClosedValue(state, PAIRING_STATES, "Pairing state");
  exactKeys(pairing, ["state", "session_id", ...PAIRING_FIELDS[state]], "Pairing");
  assertNonEmptyString(pairing.session_id, "Pairing session");
  if (state === "waiting") {
    assertNonEmptyString(pairing.pairing_code, "Pairing code");
    assertOptionalString(pairing.short_code, "Pairing short code");
    assertSafeCount(pairing.expires_at_ms, "Pairing expiry");
    assertBoolean(pairing.replaced_previous_session, "Pairing replacement");
  }
  if (state === "comparing") {
    const words = array(pairing.words, "Comparison words");
    if (words.length !== 4) throw new BridgeValidationError("Comparison words length");
    words.forEach((word) => assertNonEmptyString(word, "Comparison word"));
    assertScopedId(pairing.approver_account_id, "Comparison account");
    assertOptionalString(pairing.approver_display_name, "Comparison display name");
    assertSafeCount(pairing.expires_at_ms, "Comparison expiry");
    assertBoolean(pairing.confirmed, "Comparison confirmation");
  }
  if (state === "recovery" || state === "discard_required" || state === "failed") {
    assertClosedValue(pairing.reason,
      ["timed_out", "source_unavailable", "device_limit", "words_mismatch", "words_rejected",
        "keystore_unavailable",
        "words_timed_out", "invitation_ended", "invitation_expired", "invitation_unreachable",
        "interrupted", "withdrawn", "sync_refused", "failed"],
      "Pairing failure");
  }
  if (state === "recovery") {
    assertBoolean(pairing.history_unavailable, "Pairing history");
    assertBoolean(pairing.bootstrap_pending, "Pairing bootstrap");
  }
  if (state === "discard_required") assertBoolean(pairing.discard_started, "Pairing discard");
}

function parsePairingApproval(value: unknown): void {
  const approval = record(value, "Pairing approval");
  exactKeys(approval, ["sessionId", "words", "candidates", "accountId", "displayName", "expiresAtMs",
    "confirmed"], "Pairing approval");
  assertNonEmptyString(approval.sessionId, "Pairing approval session");
  // Exactly one of the two: words to read, or candidates to pick from.
  if ((approval.words === null) === (approval.candidates === null)) {
    throw new BridgeValidationError("Pairing approval needs words or candidates");
  }
  if (approval.words !== null) {
    const words = array(approval.words, "Pairing approval words");
    if (words.length !== 4) throw new BridgeValidationError("Pairing approval words length");
    words.forEach((word) => assertNonEmptyString(word, "Pairing approval word"));
  } else {
    const candidates = array(approval.candidates, "Pairing approval candidates");
    if (candidates.length !== 7) throw new BridgeValidationError("Pairing approval candidates length");
    candidates.forEach((word) => assertNonEmptyString(word, "Pairing approval candidate"));
  }
  assertScopedId(approval.accountId, "Pairing approval account");
  assertOptionalString(approval.displayName, "Pairing approval name");
  assertSafeCount(approval.expiresAtMs, "Pairing approval expiry");
  assertBoolean(approval.confirmed, "Pairing approval confirmation");
}

function parsePairingInvitation(value: unknown): void {
  const invitation = record(value, "Pairing invitation");
  exactKeys(invitation, ["sessionId", "state", "pairingCode", "shortCode", "expiresAtMs",
    "errorCode"], "Pairing invitation");
  assertNonEmptyString(invitation.sessionId, "Pairing invitation session");
  assertClosedValue(invitation.state, ["shown", "connecting", "approved", "failed"],
    "Pairing invitation state");
  assertOptionalString(invitation.pairingCode, "Pairing invitation code");
  assertOptionalString(invitation.shortCode, "Pairing invitation short code");
  if (invitation.state === "shown" && invitation.pairingCode === null) {
    throw new BridgeValidationError("Pairing invitation has no code while shown");
  }
  assertSafeCount(invitation.expiresAtMs, "Pairing invitation expiry");
  assertOptionalString(invitation.errorCode, "Pairing invitation error");
}

function parseDevices(value: unknown): void {
  const devices = record(value, "Devices");
  exactKeys(devices, ["manifestId", "items"], "Devices");
  assertScopedId(devices.manifestId, "Device manifest");
  for (const value of array(devices.items, "Device items")) {
    const device = record(value, "Device");
    exactKeys(device, withOptional(device, DEVICE_KEYS, "removal"), "Device");
    assertScopedId(device.deviceId, "Device id");
    assertGeneration(device.deviceGeneration, "Device generation");
    assertClosedValue(device.status,
      ["active", "pending", "revoked", "conflict", "inactive"], "Device status");
    assertBoolean(device.isLocal, "Local device");
    assertOptionalScopedId(device.irohEndpointId, "Device endpoint");
    for (const key of ["name", "platform"]) assertOptionalString(device[key], key);
    for (const key of ["addedAtMs", "lastActiveAtMs"]) {
      if (device[key] !== null) assertSafeCount(device[key], key);
    }
    for (const key of ["unused", "unseenSinceRestore", "inactive"]) {
      assertBoolean(device[key], key);
    }
    if (device.removal != null)
      assertClosedValue(device.removal, ["removing", "publishing", "failed"], "Device removal");
  }
}

export function parseAccountBackupResponse(value: unknown): AccountBackupResponse {
  const response = record(value, "Account backup response");
  exactKeys(response, ["snapshot", "verificationPositions", "backupWords"],
    "Account backup response");
  const snapshot = parseAppSnapshot(response.snapshot);
  assertNonEmptyString(response.backupWords, "Backup words");
  const positions = array(response.verificationPositions, "Verification positions");
  if (positions.length !== 3) {
    throw new BridgeValidationError("Verification positions are invalid");
  }
  positions.forEach((position) => assertSafeCount(position, "Verification position"));
  return { snapshot, backupWords: response.backupWords,
    verificationPositions: positions as [number, number, number] };
}

export function parseApprovedPairing(value: unknown): ApprovedPairingResponse {
  const response = record(value, "Approved pairing");
  exactKeys(response, ["snapshot", "pairedDeviceId", "pairedDeviceGeneration"],
    "Approved pairing");
  const snapshot = parseAppSnapshot(response.snapshot);
  assertScopedId(response.pairedDeviceId, "Paired device");
  assertGeneration(response.pairedDeviceGeneration, "Paired generation");
  return { snapshot, pairedDeviceId: response.pairedDeviceId,
    pairedDeviceGeneration: response.pairedDeviceGeneration };
}

export function parsePacketDelivery(value: unknown): PacketDeliveryResponse {
  const row = record(value, "Packet delivery");
  exactKeys(row, ["revision", "snapshot", "accountId", "peerAccountId", "deliveryId", "packetId",
    "deliveryPath", "receiptVerified", "outboxPending", "deliveryStateDegraded",
    "snapshotRefreshFailed"], "Packet delivery");
  assertSafeCount(row.revision, "Delivery revision");
  const snapshot = row.snapshot === null ? null : parseAppSnapshot(row.snapshot);
  for (const key of ["accountId", "peerAccountId", "packetId"]) assertScopedId(row[key], key);
  assertShortId(row.deliveryId, "Delivery id");
  assertClosedValue(row.deliveryPath,
    ["direct_receipt", "mailbox_submitted", "deferred"], "Delivery path");
  for (const key of ["receiptVerified", "outboxPending", "deliveryStateDegraded",
    "snapshotRefreshFailed"]) assertBoolean(row[key], key);
  return { ...row, snapshot } as unknown as PacketDeliveryResponse;
}

export function parseDeviceRevoke(value: unknown): DeviceRevokeResponse {
  const row = record(value, "Device revocation");
  exactKeys(row, ["revision", "snapshot", "deviceId", "deviceGeneration", "manifestId",
    "frozenSeq", "viewRefreshDegraded", "networkRefreshFailed", "snapshotRefreshFailed"],
  "Device revocation");
  const snapshot = row.snapshot === null ? null : parseAppSnapshot(row.snapshot);
  for (const key of ["deviceId", "manifestId"]) assertScopedId(row[key], key);
  for (const key of ["revision", "frozenSeq"]) assertSafeCount(row[key], key);
  assertGeneration(row.deviceGeneration, "Revoked generation");
  for (const key of ["viewRefreshDegraded", "networkRefreshFailed", "snapshotRefreshFailed"])
    assertBoolean(row[key], key);
  return { ...row, snapshot } as unknown as DeviceRevokeResponse;
}

export function parseDevicesRemove(value: unknown): DevicesRemoveResponse {
  const row = record(value, "Removed devices");
  exactKeys(row, ["revision", "snapshot", "removed", "pending", "incomplete"], "Removed devices");
  const snapshot = row.snapshot === null ? null : parseAppSnapshot(row.snapshot);
  assertSafeCount(row.revision, "Removal revision");
  assertSafeCount(row.removed, "Removed devices");
  assertSafeCount(row.pending, "Pending device removals");
  assertBoolean(row.incomplete, "Incomplete removal");
  return { ...row, snapshot } as unknown as DevicesRemoveResponse;
}
