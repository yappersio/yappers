import type { AppSnapshot, AccountBackupResponse, ApprovedPairingResponse, PacketDeliveryResponse, DeviceRevokeResponse, DevicesRemoveResponse } from "./backend";
import { BridgeValidationError } from "./commandErrors";
import { parseNativeSessionBinding, assertNativeCounter } from "./sessionBinding";
import {
  array, assertBoolean, assertClosedValue, assertOptionalScopedId, assertOptionalString,
  assertSafeCount, assertScopedId, assertShortId, assertNonEmptyString, record as scopedRecord,
  exactKeys as scopedExactKeys, U32_MAX,
} from "./scopedValidation";
import { parseContact, parseContactProfile } from "./contactDto";

export const ACCOUNT_RESTORE_REASONS = [
  "mailbox_unavailable", "history_not_found", "unsupported", "invalid_history",
  "discovery_unavailable", "activation_failed", "device_limit",
] as const;

function validateRestoreSnapshot(snapshot: AppSnapshot): AppSnapshot {
  // Older native builds and existing preview fixtures omit this optional field.
  if (snapshot.account.state === "ready" && snapshot.account.mailboxRecovery != null) {
    const mailbox = scopedRecord(snapshot.account.mailboxRecovery, "Mailbox recovery");
    scopedExactKeys(mailbox, ["retrying"], "Mailbox recovery");
    assertBoolean(mailbox.retrying, "Mailbox recovery retry ownership");
  }
  if (snapshot.account.state !== "recovery_required" || snapshot.account.restoreStatus == null)
    return snapshot;
  const status = scopedRecord(snapshot.account.restoreStatus, "Account restore status");
  scopedExactKeys(status, ["phase", "reason", "retrying", "binding"], "Account restore status");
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
  const binding = scopedRecord(status.binding, "Restore binding");
  scopedExactKeys(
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
  const snapshot = scopedRecord(value, "App snapshot");
  assertSafeCount(snapshot.revision, "Snapshot revision");
  const backend = scopedRecord(snapshot.backend, "Snapshot backend");
  for (const key of ["storeOpen", "contentStorageDegraded"]) assertBoolean(backend[key], key);
  for (const key of ["schemaVersion", "supportedSchemaVersion"]) assertSafeCount(backend[key], key);
  const network = scopedRecord(backend.network, "Snapshot network");
  assertClosedValue(network.state,
    ["unconfigured", "waiting_for_account", "starting", "ready", "error", "stopped"], "Network state");
  const mailbox = scopedRecord(backend.mailbox, "Snapshot mailbox");
  assertClosedValue(mailbox.state, ["disabled", "starting", "ready", "degraded", "stopped"], "Mailbox state");
  const account = scopedRecord(snapshot.account, "Snapshot account");
  assertClosedValue(account.state, ["uninitialized", "ready", "recovery_required"], "Account state");
  if (account.state === "uninitialized") {
    if (account.pairing !== null) parsePairing(account.pairing);
  } else {
    assertBoolean(account.backupPending, "Backup pending");
    const empty = account.state === "recovery_required" && account.accountId === null;
    if (empty) {
      if (account.deviceId !== null || account.deviceGeneration !== null)
        throw new BridgeValidationError("Partial recovery identity");
    } else {
      assertScopedId(account.accountId, "Account id");
      assertScopedId(account.deviceId, "Device id");
      assertSafeCount(account.deviceGeneration, "Device generation", U32_MAX);
      if (account.deviceGeneration === 0) throw new BridgeValidationError("Device generation is zero");
    }
    if (account.state === "ready") {
      if (account.profile !== null) {
        const profile = parseContactProfile(account.profile);
        assertSafeCount(profile.revision, "Profile revision");
      }
      assertOptionalString(account.friendInvite, "Friend invite");
      array(account.contacts, "Contacts").forEach(parseContact);
      assertBoolean(account.isAdmin, "Account admin");
      parseDevices(account.devices);
    }
  }
  return validateRestoreSnapshot(snapshot as unknown as AppSnapshot);
}

function parsePairing(value: unknown): void {
  const pairing = scopedRecord(value, "Pairing");
  assertNonEmptyString(pairing.session_id, "Pairing session");
  assertClosedValue(pairing.state,
    ["waiting", "catching_up", "installing", "cancelling", "recovery", "discard_required", "failed"],
    "Pairing state");
  if (pairing.state === "waiting") {
    assertNonEmptyString(pairing.pairing_code, "Pairing code");
    assertSafeCount(pairing.expires_at_ms, "Pairing expiry");
    if (pairing.replaced_previous_session !== undefined)
      assertBoolean(pairing.replaced_previous_session, "Pairing replacement");
  }
  if (["recovery", "discard_required", "failed"].includes(pairing.state)) {
    assertClosedValue(pairing.reason,
      ["timed_out", "source_unavailable", "device_limit", "interrupted", "failed"], "Pairing failure");
    if (pairing.state === "recovery") assertBoolean(pairing.history_unavailable, "Pairing history");
    if (pairing.state === "discard_required") assertBoolean(pairing.discard_started, "Pairing discard");
  }
}

function parseDevices(value: unknown): void {
  const devices = scopedRecord(value, "Devices");
  assertScopedId(devices.manifestId, "Device manifest");
  for (const value of array(devices.items, "Device items")) {
    const device = scopedRecord(value, "Device");
    assertScopedId(device.deviceId, "Device id");
    assertSafeCount(device.deviceGeneration, "Device generation", U32_MAX);
    if (device.deviceGeneration === 0) throw new BridgeValidationError("Device generation is zero");
    assertClosedValue(device.status, ["active", "pending", "revoked", "conflict", "inactive"], "Device status");
    assertBoolean(device.isLocal, "Local device");
    assertOptionalScopedId(device.irohEndpointId, "Device endpoint");
    for (const key of ["name", "platform"]) assertOptionalString(device[key], key);
    for (const key of ["addedAtMs", "lastActiveAtMs"]) {
      if (device[key] !== null) assertSafeCount(device[key], key);
    }
    for (const key of ["unused", "inactive"]) {
      if (device[key] !== undefined) assertBoolean(device[key], key);
    }
  }
}

export function parseAccountBackupResponse(value: unknown): AccountBackupResponse {
  const response = scopedRecord(value, "Account backup response");
  const snapshot = parseAppSnapshot(response.snapshot);
  assertNonEmptyString(response.backupWords, "Backup words");
  const positions = array(response.verificationPositions, "Verification positions");
  if (positions.length !== 3) throw new BridgeValidationError("Verification positions are invalid");
  positions.forEach((position) => assertSafeCount(position, "Verification position"));
  return { snapshot, backupWords: response.backupWords, verificationPositions: positions as [number, number, number] };
}

export function parseApprovedPairing(value: unknown): ApprovedPairingResponse {
  const response = scopedRecord(value, "Approved pairing");
  const snapshot = parseAppSnapshot(response.snapshot);
  assertScopedId(response.pairedDeviceId, "Paired device");
  assertSafeCount(response.pairedDeviceGeneration, "Paired generation", U32_MAX);
  if (response.pairedDeviceGeneration === 0) throw new BridgeValidationError("Paired generation is zero");
  return { snapshot, pairedDeviceId: response.pairedDeviceId, pairedDeviceGeneration: response.pairedDeviceGeneration };
}

export function parsePacketDelivery(value: unknown): PacketDeliveryResponse {
  const row = scopedRecord(value, "Packet delivery");
  assertSafeCount(row.revision, "Delivery revision");
  const snapshot = row.snapshot === null ? null : parseAppSnapshot(row.snapshot);
  for (const key of ["accountId", "peerAccountId", "packetId"]) assertScopedId(row[key], key);
  assertShortId(row.deliveryId, "Delivery id");
  assertClosedValue(row.deliveryPath, ["direct_receipt", "mailbox_submitted", "deferred"], "Delivery path");
  for (const key of ["receiptVerified", "outboxPending", "deliveryStateDegraded", "snapshotRefreshFailed"])
    assertBoolean(row[key], key);
  return { ...row, snapshot } as unknown as PacketDeliveryResponse;
}

export function parseDeviceRevoke(value: unknown): DeviceRevokeResponse {
  const row = scopedRecord(value, "Device revocation");
  const snapshot = row.snapshot === null ? null : parseAppSnapshot(row.snapshot);
  for (const key of ["deviceId", "manifestId"]) assertScopedId(row[key], key);
  for (const key of ["revision", "frozenSeq"]) assertSafeCount(row[key], key);
  assertSafeCount(row.deviceGeneration, "Revoked generation", U32_MAX);
  for (const key of ["viewRefreshDegraded", "networkRefreshFailed", "snapshotRefreshFailed"])
    assertBoolean(row[key], key);
  return { ...row, snapshot } as unknown as DeviceRevokeResponse;
}

export function parseDevicesRemove(value: unknown): DevicesRemoveResponse {
  const row = scopedRecord(value, "Removed devices");
  const snapshot = row.snapshot === null ? null : parseAppSnapshot(row.snapshot);
  assertSafeCount(row.revision, "Removal revision");
  assertSafeCount(row.removed, "Removed devices");
  assertBoolean(row.incomplete, "Incomplete removal");
  return { ...row, snapshot } as unknown as DevicesRemoveResponse;
}
