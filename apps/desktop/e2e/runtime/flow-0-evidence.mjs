import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdir, rename, unlink, writeFile } from "node:fs/promises";
import path from "node:path";

import { assertObserverShape } from "./backup-confirmation-observer.mjs";
import { assertMessageEntryCorrelation } from "./flow-0-message-entry-correlation.mjs";
import { assertProductCanonicalCorrelation } from "./flow-0-product-canonical-correlation.mjs";

const MAX_EVIDENCE_BYTES = 1_048_576;

export async function writeFlow0Evidence(file, value, secretValues) {
  assertFlow0Evidence(value);
  assert.ok(secretValues.length > 0, "Flow 0 evidence secret registry is empty");
  const bytes = Buffer.from(`${JSON.stringify(value, null, 2)}\n`, "utf8");
  assert.ok(bytes.length <= MAX_EVIDENCE_BYTES, "Flow 0 evidence exceeds 1 MiB");
  for (const secret of secretValues) {
    assert.equal(typeof secret, "string");
    assert.ok(secret.length > 0);
    assert.equal(
      bytes.includes(Buffer.from(secret, "utf8")),
      false,
      "Flow 0 evidence contains secret bytes",
    );
  }
  await mkdir(path.dirname(file), { recursive: true });
  const temporary = `${file}.tmp-${process.pid}-${randomUUID()}`;
  try {
    await writeFile(temporary, bytes, { flag: "wx" });
    await rename(temporary, file);
  } finally {
    await unlink(temporary).catch((error) => {
      if (error?.code !== "ENOENT") throw error;
    });
  }
}

export function assertFlow0Evidence(value) {
  assertExactKeys(value, [
    "complete",
    "execution",
    "phases",
    "backupFormCorrelation",
    "backupLeafCorrelation",
    "backupCorrelation",
    "friendCorrelation",
    "friendSyncDiagnostics",
    "messageEntryCorrelation",
    "productCanonicalCorrelation",
    "accountDevice",
    "friendship",
    "messages",
    "relationshipControls",
    "failure",
  ]);
  assert.equal(typeof value.complete, "boolean");
  assertExactKeys(value.execution, [
    "executionHead",
    "runtimeSourceSha",
    "binarySha256",
    "harnessSha256",
    "sharedHarnessSha256",
    "isolatedClients",
    "manualRetryCount",
    "productRetryActions",
    "teardownStatus",
    "processLeak",
    "redactionResult",
  ]);
  assert.match(value.execution.executionHead, /^[0-9a-f]{40}$/u);
  assert.match(value.execution.runtimeSourceSha, /^[0-9a-f]{40}$/u);
  for (const key of ["binarySha256", "harnessSha256", "sharedHarnessSha256"]) {
    assert.match(value.execution[key], /^[0-9a-f]{64}$/u);
  }
  assert.equal(value.execution.isolatedClients, true);
  assert.equal(value.execution.manualRetryCount, 0);
  assert.ok(Number.isSafeInteger(value.execution.productRetryActions));
  assert.ok(value.execution.productRetryActions >= 0 && value.execution.productRetryActions <= 1);
  assert.match(value.execution.teardownStatus, /^(complete|failed)$/u);
  assert.equal(typeof value.execution.processLeak, "boolean");
  assert.match(value.execution.redactionResult, /^(pending|green|failed)$/u);
  assert.ok(Array.isArray(value.phases) && value.phases.length <= 16);
  for (const item of value.phases) {
    assertExactKeys(item, ["name", "status"]);
    assert.match(item.name, /^[a-z0-9_]{1,64}$/u);
    assert.equal(item.status, "passed");
  }
  validateBackupFormCorrelation(value.backupFormCorrelation);
  if (value.backupLeafCorrelation !== null) {
    assertObserverShape(value.backupLeafCorrelation);
  }
  validateBackupCorrelation(value.backupCorrelation);
  validateFriendCorrelation(value.friendCorrelation);
  validateFriendSyncDiagnostics(value.friendSyncDiagnostics);
  if (value.messageEntryCorrelation !== null) {
    assertMessageEntryCorrelation(value.messageEntryCorrelation);
  }
  if (value.productCanonicalCorrelation !== null) {
    assertProductCanonicalCorrelation(value.productCanonicalCorrelation);
  }
  if (value.complete) {
    assert.equal(
      value.productCanonicalCorrelation?.frontendCanonicalSawAcceptedPeer,
      true,
      "complete Flow 0 requires GREEN product-canonical correlation",
    );
  }
  if (value.failure !== null) {
    assertExactKeys(value.failure, ["phase", "code"]);
    assert.match(value.failure.phase, /^[a-z0-9_]{1,64}$/u);
    assert.match(value.failure.code, /^[a-z0-9_]{1,64}$/u);
  }
  validateAccountDevice(value.accountDevice, value.complete);
  validateBoundedJson(value.friendship, "friendship");
  validateBoundedJson(value.messages, "messages");
  validateBoundedJson(value.relationshipControls, "relationshipControls");
}

function validateBackupFormCorrelation(value) {
  if (value === null) return;
  assertExactKeys(value, [
    "fieldCount",
    "labelsParsed",
    "valuesMatchExpected",
    "submitEnabled",
  ]);
  assert.ok(Number.isSafeInteger(value.fieldCount));
  assert.ok(value.fieldCount >= 0 && value.fieldCount <= 8);
  assert.equal(typeof value.labelsParsed, "boolean");
  assert.equal(typeof value.valuesMatchExpected, "boolean");
  assert.equal(typeof value.submitEnabled, "boolean");
}

function validateFriendSyncDiagnostics(value) {
  if (value === null) return;
  assertExactKeys(value, ["a1", "a2"]);
  for (const key of ["a1", "a2"]) validateAccountSyncDiagnostic(value[key]);
}

function validateAccountSyncDiagnostic(value) {
  assert.ok(value !== null && typeof value === "object" && !Array.isArray(value));
  if (value.state !== "observed") {
    assertExactKeys(value, ["state"]);
    assert.match(value.state, /^(not_observed|query_failed|invalid_shape)$/u);
    return;
  }
  assertExactKeys(value, [
    "state",
    "trigger",
    "routesConsidered",
    "succeeded",
    "deferred",
    "failed",
    "documentsProcessed",
    "localStateFailures",
    "routeUnavailableFailures",
    "peerAuthorityFailures",
    "catalogFailures",
    "peerGovernanceFailures",
    "deviceSyncFailures",
    "manifestRefreshFailures",
    "runtimeTaskFailures",
    "attemptTimeoutFailures",
    "accountSyncRoutes",
    "unresolvedAccountSyncDevices",
    "deviceSync",
  ]);
  assert.match(value.trigger, /^(startup|account_mutation|interval|route_upsert|recovery_coalesced)$/u);
  for (const key of [
    "routesConsidered",
    "succeeded",
    "deferred",
    "failed",
    "documentsProcessed",
    "localStateFailures",
    "routeUnavailableFailures",
    "peerAuthorityFailures",
    "catalogFailures",
    "peerGovernanceFailures",
    "deviceSyncFailures",
    "manifestRefreshFailures",
    "runtimeTaskFailures",
    "attemptTimeoutFailures",
  ]) {
    assert.ok(Number.isSafeInteger(value[key]) && value[key] >= 0 && value[key] <= 0xffff_ffff);
  }
  const routesNull = value.accountSyncRoutes === null && value.unresolvedAccountSyncDevices === null;
  const routesBounded =
    Number.isSafeInteger(value.accountSyncRoutes) &&
    value.accountSyncRoutes >= 0 &&
    value.accountSyncRoutes <= 0xffff &&
    Number.isSafeInteger(value.unresolvedAccountSyncDevices) &&
    value.unresolvedAccountSyncDevices >= 0 &&
    value.unresolvedAccountSyncDevices <= 0xffff;
  assert.equal(routesNull || routesBounded, true);
  assert.ok(Array.isArray(value.deviceSync) && value.deviceSync.length <= 8);
  for (const item of value.deviceSync) {
    assertExactKeys(item, ["direction", "outcome", "failureCode", "byteCount"]);
    assert.match(item.direction, /^(inbound|outbound|internal)$/u);
    assert.match(
      item.outcome,
      /^(connected|accepted|rejected|malformed|invalid_signature|timed_out|rate_limited|retry_scheduled|transport_error|progress|completed|cancelled|authority_recovery_required|authority_unavailable|authority_conflict)$/u,
    );
    assert.ok(
      item.failureCode === null ||
        (Number.isSafeInteger(item.failureCode) && item.failureCode >= 0 && item.failureCode <= 0xffff),
    );
    assert.ok(Number.isSafeInteger(item.byteCount) && item.byteCount >= 0);
  }
}

function validateFriendCorrelation(value) {
  if (value === null) return;
  assertExactKeys(value, [
    "requestOutcome",
    "requestDeliveryPath",
    "requestOutboxPending",
    "a1",
    "a2",
    "b",
  ]);
  assert.match(value.requestOutcome, /^(direct_verified|mailbox_submitted|deferred|degraded)$/u);
  assert.match(value.requestDeliveryPath, /^(direct_receipt|mailbox_submitted|deferred)$/u);
  assert.equal(typeof value.requestOutboxPending, "boolean");
  for (const key of ["a1", "a2", "b"]) {
    assert.match(
      value[key],
      /^(not_observed|query_error|missing|pending|ignored|accepted|blocked)$/u,
    );
  }
}

function validateAccountDevice(value, complete) {
  if (value === null) {
    assert.equal(complete, false, "complete Flow 0 requires account/device evidence");
    return;
  }
  assertExactKeys(value, [
    "backupResumed",
    "pairedAccountExact",
    "pairedDeviceDistinct",
    "pairedRestartExact",
    "pairedRootSeedAbsent",
    "revokedFutureAuthoringRejected",
    "revokedAttemptDisposition",
    "activeOwnerContinued",
  ]);
  for (const key of [
    "backupResumed",
    "pairedAccountExact",
    "pairedDeviceDistinct",
    "pairedRestartExact",
    "pairedRootSeedAbsent",
    "revokedFutureAuthoringRejected",
    "activeOwnerContinued",
  ]) {
    assert.ok(value[key] === null || typeof value[key] === "boolean");
  }
  assert.ok(
    value.revokedAttemptDisposition === null ||
      /^(?:local_rejected|remote_sender_authority)$/u.test(value.revokedAttemptDisposition),
  );
  if (complete) {
    for (const key of [
      "backupResumed",
      "pairedAccountExact",
      "pairedDeviceDistinct",
      "pairedRestartExact",
      "pairedRootSeedAbsent",
      "revokedFutureAuthoringRejected",
      "activeOwnerContinued",
    ]) {
      assert.equal(value[key], true, `complete Flow 0 requires ${key}`);
    }
    assert.notEqual(value.revokedAttemptDisposition, null);
  }
}

function validateBackupCorrelation(value) {
  if (value === null) return;
  assertExactKeys(value, [
    "action",
    "visibleStage",
    "visibleError",
    "buttonState",
    "accountState",
    "backupPending",
    "disposition",
  ]);
  assert.equal(value.action, "confirm_submitted");
  assert.match(value.visibleStage, /^(home|finalization|profile|recovery|verify_backup|unknown)$/u);
  assert.match(
    value.visibleError,
    /^(none|words_mismatch|not_pending|resume_failed|response_invalid|other_visible_error)$/u,
  );
  assert.match(value.buttonState, /^(verifying|ready|absent|unknown)$/u);
  assert.match(value.accountState, /^(ready|recovery_required|uninitialized|unknown)$/u);
  assert.ok(value.backupPending === null || typeof value.backupPending === "boolean");
  assert.match(
    value.disposition,
    /^(home_visible|finalization_visible|visible_error|recovery_required|command_not_invoked|command_in_flight|command_typed_error|canonical_complete_route_missing|settled_pending_without_error|transition_unresolved|capture_unavailable)$/u,
  );
}

function validateBoundedJson(value, location) {
  if (value === null) return;
  assert.ok(typeof value === "object" && !Array.isArray(value), `${location} must be an object`);
  for (const [key, item] of Object.entries(value)) {
    assert.match(key, /^[a-z][A-Za-z0-9]{0,63}$/u, `${location}.${key} key invalid`);
    if (typeof item === "boolean") continue;
    if (typeof item === "number") {
      assert.ok(Number.isSafeInteger(item) && item >= 0 && item <= 1_000_000);
      continue;
    }
    if (typeof item === "string") {
      assert.ok(Buffer.byteLength(item, "utf8") <= 64);
      assert.match(item, /^[a-z0-9_]{1,64}$/u);
      continue;
    }
    validateBoundedJson(item, `${location}.${key}`);
  }
}

function assertExactKeys(value, keys) {
  assert.ok(value !== null && typeof value === "object" && !Array.isArray(value));
  assert.deepEqual(Object.keys(value), keys);
}
