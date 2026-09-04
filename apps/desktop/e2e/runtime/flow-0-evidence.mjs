import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdir, rename, unlink, writeFile } from "node:fs/promises";
import path from "node:path";

import { assertObserverShape } from "./backup-confirmation-observer.mjs";
import { assertMessageEntryCorrelation } from "./flow-0-message-entry-correlation.mjs";
import { assertProductCanonicalCorrelation } from "./flow-0-product-canonical-correlation.mjs";

const MAX_EVIDENCE_BYTES = 1_048_576;
const FLOW_0_EVIDENCE_KEYS = [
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
];
const FLOW_0_EVIDENCE_KEYS_WITH_FAILURE_DIAGNOSTICS = [
  ...FLOW_0_EVIDENCE_KEYS.slice(0, 8),
  "failureDiagnostics",
  ...FLOW_0_EVIDENCE_KEYS.slice(8),
];
const CHILD_RUNTIME_STATES = new Set([
  "attachment_reconciliation",
  "content_provider_lifecycle",
  "room_content_provider_live",
  "room_branding_provider_lifecycle",
  "room_branding_provider_live",
  "room_branding_recovery",
  "protocol_server",
  "mailbox_poll",
  "account_recovery_discovery",
  "joined_space_lifecycle",
  "room_durability_repair",
  "room_live_delivery",
  "room_live_prewarm",
  "room_join_bootstrap",
  "account_sync",
  "route_publication",
  "manifest_refresh",
  "delivery_retry",
  "room_terminal_governance_retry",
  "inbox_processing",
  "relationship_publication",
  "unavailable",
]);
const NETWORK_FAILURE_CODES = new Set([
  "account_state_unavailable",
  "content_storage",
  "embedded_mailbox_config",
  "embedded_mailbox_service",
  "embedded_mailbox_route",
  "runtime_unavailable",
  "network_generation_exhausted",
  "network_shutdown",
  "mailbox_shutdown",
  "shutdown_interrupted",
  "content_shutdown",
  "supervisor_stopped",
  "cleanup_ambiguous",
  "restart_counter_exhausted",
  "authority_unstable",
  "mailbox_route",
  "refresh_stop_failed",
  "restart_validation_stop_failed",
  "account_not_initialized",
  "clock_unavailable",
  "clock_overflow",
  "child_shutdown",
  "startup_cleanup",
  "relationship_publication_startup_fatal",
  "inbox_processing_startup_fatal",
  "authority_restart_required",
  "protocol",
  "rebuild_synced_relationship_descriptor_mismatch",
  "rebuild_synced_relationship_governance_mismatch",
  "rebuild_synced_relationship_peer_authority_missing",
  "rebuild_prepare",
  "rebuild_candidate_changed",
  "rebuild_candidate_mismatch",
  "rebuild_store",
  "rebuild_authority",
  "manifest_authority",
  "hub_card",
  "device_route",
  "endpoint_hints",
  "delivery_retry",
  "room_join_bootstrap",
  "mailbox_inbox",
  "local_mailbox_route",
  "mailbox_poll",
  "manifest_refresh",
  "route_publication",
  "account_sync",
  "joined_space_lifecycle_runtime_closed",
  "joined_space_lifecycle",
  "room_durability_repair",
  "inbox_processing",
  "account_recovery_discovery",
  "relationship_publication",
  "room_terminal_governance_retry",
  "content_provider_lifecycle",
  "branding_provider_lifecycle",
  "room_live",
  "pairing_runtime",
  "local_account_activation",
]);
const STARTUP_FAILURE_CODES = new Set([
  ...NETWORK_FAILURE_CODES,
  "caller_cancelled",
  "unwind",
  "route_publication_invalid_config",
  "route_publication_runtime_closed",
  "route_publication_startup_already_observed",
  "route_publication_runtime_join",
  "route_publication_shutdown_timeout",
  "route_publication_clock_unavailable",
  "route_publication_clock_overflow",
  "route_publication_blocking_task",
  "route_publication_superseded",
  "route_publication_target_derivation",
  "route_publication_target_checkpoint_synced_relationship_descriptor_mismatch",
  "route_publication_target_checkpoint_synced_relationship_governance_mismatch",
  "route_publication_target_checkpoint_synced_relationship_peer_authority_missing",
  "route_publication_target_checkpoint_prepare",
  "route_publication_target_checkpoint_candidate_changed",
  "route_publication_target_checkpoint_candidate_mismatch",
  "route_publication_target_checkpoint_store",
  "route_publication_target_checkpoint_authority",
  "route_publication_target_peer_card_load",
  "route_publication_local_hub_card",
  "route_publication_canonical",
  "route_publication_device_route",
  "route_publication_manifest_authority",
  "route_publication_complete_governance",
  "route_publication_manifest",
  "route_publication_manifest_refresh",
  "route_publication_endpoint_hints",
  "route_publication_accepted_contact_resolver",
  "route_publication_room_live",
]);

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

export function flow0EvidenceErrorCode(error) {
  if (error instanceof assert.AssertionError && error.code === "ERR_ASSERTION") {
    return "flow0_assertion_failed";
  }
  if (error !== null && typeof error === "object" && typeof error.code === "string") {
    return error.code;
  }
  return "flow0_failed";
}

export function assertFlow0Evidence(value) {
  const hasFailureDiagnostics = Object.hasOwn(value, "failureDiagnostics");
  assertExactKeys(
    value,
    hasFailureDiagnostics ? FLOW_0_EVIDENCE_KEYS_WITH_FAILURE_DIAGNOSTICS : FLOW_0_EVIDENCE_KEYS,
  );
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
  if (hasFailureDiagnostics) validateFailureDiagnostics(value.failureDiagnostics);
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

function validateFailureDiagnostics(value) {
  if (value === null) return;
  assert.ok(Array.isArray(value) && value.length <= 1);
  for (const item of value) {
    assertExactKeys(item, [
      "clientId",
      "diagnosticStatus",
      "diagnosticReason",
      "networkState",
      "networkFailure",
      "aggregateState",
      "childState",
      "startupFailureCode",
      "mailboxState",
    ]);
    assert.match(item.clientId, /^(a1|a2|b|c)$/u);
    assert.match(item.diagnosticStatus, /^(available|unavailable)$/u);
    assert.match(
      item.diagnosticReason,
      /^(captured|invoke_timeout|invoke_failed|snapshot_unavailable)$/u,
    );
    assert.equal(
      item.diagnosticStatus === "available",
      item.diagnosticReason === "captured",
      "available diagnostics must be captured",
    );
    assert.match(
      item.networkState,
      /^(starting|ready|error|stopped|waiting_for_account|unconfigured|unavailable)$/u,
    );
    assert.ok(item.networkFailure === null || NETWORK_FAILURE_CODES.has(item.networkFailure));
    assert.match(item.aggregateState, /^(full|recovery|shutting_down|stopped|unavailable)$/u);
    assert.equal(CHILD_RUNTIME_STATES.has(item.childState), true);
    assert.ok(item.startupFailureCode === null || STARTUP_FAILURE_CODES.has(item.startupFailureCode));
    assert.match(
      item.mailboxState,
      /^(disabled|starting|ready|degraded|stopped|unavailable)$/u,
    );
    if (item.diagnosticReason === "snapshot_unavailable") {
      assert.equal(item.networkState, "unavailable");
      assert.equal(item.mailboxState, "unavailable");
    } else {
      assert.notEqual(item.networkState, "unavailable");
    }
  }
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
