import assert from "node:assert/strict";
import { mkdtemp, readFile, readdir, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";

import {
  assertFlow0Evidence,
  flow0EvidenceErrorCode,
  writeFlow0Evidence,
} from "./flow-0-evidence.mjs";
import { createFlow0ProductCanonicalCorrelation } from "./flow-0-product-canonical-correlation.mjs";

const root = await mkdtemp(path.join(os.tmpdir(), "hub-flow0-evidence-test-"));
const file = path.join(root, "evidence.json");

try {
  let assertionError;
  try {
    assert.equal(1, 2);
  } catch (error) {
    assertionError = error;
  }
  assert.equal(flow0EvidenceErrorCode(assertionError), "flow0_assertion_failed");
  assert.equal(
    flow0EvidenceErrorCode({ code: "packet_network_unavailable" }),
    "packet_network_unavailable",
  );
  assert.equal(flow0EvidenceErrorCode({ code: "ERR_ASSERTION" }), "ERR_ASSERTION");

  const success = fixture();
  assert.doesNotThrow(() => assertFlow0Evidence(success));
  const noFailureDiagnostics = fixture();
  delete noFailureDiagnostics.failureDiagnostics;
  assert.doesNotThrow(() => assertFlow0Evidence(noFailureDiagnostics));
  const finalization = fixture();
  finalization.backupCorrelation.visibleStage = "finalization";
  finalization.backupCorrelation.disposition = "finalization_visible";
  assert.doesNotThrow(() => assertFlow0Evidence(finalization));
  const friendQueryError = fixture();
  friendQueryError.complete = false;
  friendQueryError.friendCorrelation.a1 = "query_error";
  friendQueryError.friendCorrelation.a2 = "not_observed";
  assert.doesNotThrow(() => assertFlow0Evidence(friendQueryError));
  const failure = fixture();
  failure.complete = false;
  failure.execution.teardownStatus = "failed";
  failure.execution.processLeak = true;
  failure.execution.redactionResult = "failed";
  failure.failure = { phase: "teardown", code: "process_leak" };
  assert.doesNotThrow(() => assertFlow0Evidence(failure));
  for (const diagnostic of [
    failureDiagnostic({ networkState: "starting", mailboxState: "starting" }),
    failureDiagnostic({
      networkState: "error",
      networkFailure: "mailbox_route",
      childState: "mailbox_poll",
      startupFailureCode: "mailbox_route",
      mailboxState: "degraded",
    }),
    failureDiagnostic({
      networkState: "stopped",
      aggregateState: "stopped",
      mailboxState: "stopped",
    }),
  ]) {
    const evidence = fixture();
    evidence.complete = false;
    evidence.failureDiagnostics = [diagnostic];
    assert.doesNotThrow(() => assertFlow0Evidence(evidence));
  }
  const unavailableDiagnostic = fixture();
  unavailableDiagnostic.complete = false;
  unavailableDiagnostic.failureDiagnostics = [
    failureDiagnostic({
      diagnosticStatus: "unavailable",
      diagnosticReason: "snapshot_unavailable",
      networkState: "unavailable",
      aggregateState: "unavailable",
      childState: "unavailable",
      mailboxState: "unavailable",
    }),
  ];
  assert.doesNotThrow(() => assertFlow0Evidence(unavailableDiagnostic));
  const invokeFailedDiagnostic = fixture();
  invokeFailedDiagnostic.complete = false;
  invokeFailedDiagnostic.failureDiagnostics = [
    failureDiagnostic({
      diagnosticStatus: "unavailable",
      diagnosticReason: "invoke_failed",
      networkState: "error",
      networkFailure: "runtime_unavailable",
      aggregateState: "unavailable",
      childState: "unavailable",
      mailboxState: "degraded",
    }),
  ];
  assert.doesNotThrow(() => assertFlow0Evidence(invokeFailedDiagnostic));
  for (const startupFailureCode of [
    "caller_cancelled",
    "unwind",
    "route_publication_runtime_closed",
    "route_publication_device_route",
    "route_publication_room_live",
    "route_publication_target_checkpoint_synced_relationship_descriptor_mismatch",
    "route_publication_target_checkpoint_synced_relationship_governance_mismatch",
    "route_publication_target_checkpoint_synced_relationship_peer_authority_missing",
    "route_publication_target_checkpoint_prepare",
    "route_publication_target_checkpoint_candidate_changed",
    "route_publication_target_checkpoint_candidate_mismatch",
    "route_publication_target_checkpoint_store",
    "route_publication_target_checkpoint_authority",
  ]) {
    const lifecycleFailure = fixture();
    lifecycleFailure.complete = false;
    lifecycleFailure.failureDiagnostics = [failureDiagnostic({ startupFailureCode })];
    assert.doesNotThrow(() => assertFlow0Evidence(lifecycleFailure));
  }
  for (const invalidStartupFailureCode of [
    "route_publication_target_checkpoint_rebuild",
    "route_publication_target_checkpoint_future",
  ]) {
    const invalidStartup = fixture();
    invalidStartup.failureDiagnostics = [
      failureDiagnostic({ startupFailureCode: invalidStartupFailureCode }),
    ];
    assert.throws(() => assertFlow0Evidence(invalidStartup));
  }

  const retry = fixture();
  retry.execution.manualRetryCount = 1;
  assert.throws(() => assertFlow0Evidence(retry));
  const extra = fixture();
  extra.rawPath = "forbidden";
  assert.throws(() => assertFlow0Evidence(extra));
  const diagnosticExtra = fixture();
  diagnosticExtra.failureDiagnostics = [failureDiagnostic({ rawAccountId: "raw-account" })];
  assert.throws(() => assertFlow0Evidence(diagnosticExtra));
  for (const rawDiagnosticValue of ["raw-account", "raw_account", "C:\\\\secret\\route", "secret value"]) {
    const rawDiagnostic = fixture();
    rawDiagnostic.failureDiagnostics = [failureDiagnostic({ networkFailure: rawDiagnosticValue })];
    assert.throws(() => assertFlow0Evidence(rawDiagnostic));
  }
  const unknownOwner = fixture();
  unknownOwner.failureDiagnostics = [failureDiagnostic({ aggregateState: "future_owner" })];
  assert.throws(() => assertFlow0Evidence(unknownOwner));
  for (const impossibleNetworkFailure of [
    "caller_cancelled",
    "unwind",
    "route_publication_runtime_closed",
  ]) {
    const invalidNetworkFailure = fixture();
    invalidNetworkFailure.failureDiagnostics = [
      failureDiagnostic({ networkFailure: impossibleNetworkFailure }),
    ];
    assert.throws(() => assertFlow0Evidence(invalidNetworkFailure));
  }
  const invalidDisposition = fixture();
  invalidDisposition.backupCorrelation.disposition = "invented_success";
  assert.throws(() => assertFlow0Evidence(invalidDisposition));
  const notInvoked = fixture();
  notInvoked.complete = false;
  notInvoked.backupLeafCorrelation = {
    resetCount: 1,
    started: false,
    terminal: "pending",
    sealed: false,
    submitEventCount: 0,
    invocationCount: 0,
    duplicateObserved: false,
    returnedRevision: null,
    returnedAccountState: null,
    returnedBackupPending: null,
    errorCode: null,
  };
  notInvoked.backupCorrelation = {
    action: "confirm_submitted",
    visibleStage: "unknown",
    visibleError: "none",
    buttonState: "unknown",
    accountState: "unknown",
    backupPending: null,
    disposition: "command_not_invoked",
  };
  assert.doesNotThrow(() => assertFlow0Evidence(notInvoked));
  const saturatedFields = fixture();
  saturatedFields.backupFormCorrelation.fieldCount = 9;
  assert.throws(() => assertFlow0Evidence(saturatedFields));
  const deviceSyncTemplate = fixture().friendSyncDiagnostics.a1.deviceSync[0];
  const tooManyDeviceSync = fixture();
  tooManyDeviceSync.friendSyncDiagnostics.a1.deviceSync = Array.from(
    { length: 9 },
    () => ({ ...deviceSyncTemplate }),
  );
  assert.throws(() => assertFlow0Evidence(tooManyDeviceSync));
  for (const mutation of [
    (item) => { item.occurredAtMs = 1; },
    (item) => { item.direction = "sideways"; },
    (item) => { item.outcome = "invented"; },
    (item) => { item.failureCode = 65_536; },
    (item) => { item.byteCount = -1; },
  ]) {
    const invalid = fixture();
    mutation(invalid.friendSyncDiagnostics.a1.deviceSync[0]);
    assert.throws(() => assertFlow0Evidence(invalid));
  }
  const rawIdentity = fixture();
  rawIdentity.backupCorrelation.accountId = "raw-account";
  assert.throws(() => assertFlow0Evidence(rawIdentity));
  const messageEntryExtra = fixture();
  messageEntryExtra.messageEntryCorrelation.row.rawAccountId = "raw-account";
  assert.throws(() => assertFlow0Evidence(messageEntryExtra));
  const messageEntryRawToken = fixture();
  messageEntryRawToken.messageEntryCorrelation.peerToken = "raw-account";
  assert.throws(() => assertFlow0Evidence(messageEntryRawToken));
  const messageEntryInventedReady = fixture();
  messageEntryInventedReady.messageEntryCorrelation.readyForOnlinePairedDm = false;
  assert.throws(() => assertFlow0Evidence(messageEntryInventedReady));
  const productCanonicalExtra = fixture();
  productCanonicalExtra.productCanonicalCorrelation.observer.rawRevision = 9;
  assert.throws(() => assertFlow0Evidence(productCanonicalExtra));
  const productCanonicalInvented = fixture();
  productCanonicalInvented.productCanonicalCorrelation.frontendCanonicalSawAcceptedPeer = false;
  assert.throws(() => assertFlow0Evidence(productCanonicalInvented));
  const completeWithValidRedCanonical = fixture();
  completeWithValidRedCanonical.complete = false;
  completeWithValidRedCanonical.productCanonicalCorrelation.observer.disposition =
    "capture_failed";
  completeWithValidRedCanonical.productCanonicalCorrelation.frontendCanonicalSawAcceptedPeer = false;
  assert.doesNotThrow(() => assertFlow0Evidence(completeWithValidRedCanonical));
  completeWithValidRedCanonical.complete = true;
  assert.throws(
    () => assertFlow0Evidence(completeWithValidRedCanonical),
    /complete Flow 0 requires GREEN product-canonical correlation/u,
  );
  const invalidRevokeDisposition = fixture();
  invalidRevokeDisposition.accountDevice.revokedAttemptDisposition = "pending_spinner";
  assert.throws(() => assertFlow0Evidence(invalidRevokeDisposition));

  await assert.rejects(
    writeFlow0Evidence(file, fixture(), ["embedded_recipient_offline_deferred"]),
    /secret bytes/u,
  );
  assert.deepEqual(await readdir(root), []);

  await writeFlow0Evidence(file, fixture(), ["absent-secret"]);
  const written = JSON.parse(await readFile(file, "utf8"));
  assert.deepEqual(written, fixture());

  const correlationSecrets = [];
  const correlation = createFlow0ProductCanonicalCorrelation({
    runSecret: Buffer.alloc(32, 6),
    registerSecret: (value) => correlationSecrets.push(value),
  });
  correlation.reset();
  correlation.begin({
    ownerAccountId: "owner-raw",
    peerAccountId: "peer-raw",
  });
  correlation.recordEvaluation({
    evaluationId: 1,
    product: {
      status: "completed",
      commandOpened: true,
      query: "peer-raw",
      fullQueryEntered: true,
      options: [
        { kind: "people", title: "Peer raw" },
        { kind: "messages", title: "Peer raw" },
      ],
      exactPeopleOptionCount: 1,
      exactMessageOptionCount: 1,
    },
    observer: transientObserverResult(),
  });
  correlation.recordPeopleState({
    searchObserved: true,
    search: "",
    acceptedTabVisible: true,
    acceptedTabSelected: true,
  });
  const withCorrelation = fixture();
  withCorrelation.productCanonicalCorrelation = correlation.seal();
  correlation.clear();
  assert.equal(correlationSecrets.includes("accepted"), false);
  const correlationFile = path.join(root, "correlation-evidence.json");
  await writeFlow0Evidence(correlationFile, withCorrelation, [
    ...correlationSecrets,
    "absent-correlation-secret",
  ]);
  assert.deepEqual(
    (await readdir(root)).sort(),
    ["correlation-evidence.json", "evidence.json"],
  );
} finally {
  await rm(root, { recursive: true, force: true });
}

process.stdout.write("Flow 0 evidence tests passed.\n");

function fixture() {
  return {
    complete: true,
    execution: {
      executionHead: "1".repeat(40),
      runtimeSourceSha: "2".repeat(40),
      binarySha256: "3".repeat(64),
      harnessSha256: "4".repeat(64),
      sharedHarnessSha256: "5".repeat(64),
      isolatedClients: true,
      manualRetryCount: 0,
      productRetryActions: 1,
      teardownStatus: "complete",
      processLeak: false,
      redactionResult: "green",
    },
    phases: [{ name: "account_backup_resume", status: "passed" }],
    backupFormCorrelation: {
      fieldCount: 3,
      labelsParsed: true,
      valuesMatchExpected: true,
      submitEnabled: true,
    },
    backupLeafCorrelation: {
      resetCount: 1,
      started: true,
      terminal: "completed",
      sealed: true,
      submitEventCount: 1,
      invocationCount: 1,
      duplicateObserved: false,
      returnedRevision: 8,
      returnedAccountState: "ready",
      returnedBackupPending: false,
      errorCode: null,
    },
    backupCorrelation: {
      action: "confirm_submitted",
      visibleStage: "home",
      visibleError: "none",
      buttonState: "absent",
      accountState: "ready",
      backupPending: false,
      disposition: "home_visible",
    },
    friendCorrelation: {
      requestOutcome: "direct_verified",
      requestDeliveryPath: "direct_receipt",
      requestOutboxPending: false,
      a1: "accepted",
      a2: "accepted",
      b: "accepted",
    },
    friendSyncDiagnostics: {
      a1: {
        state: "observed",
        trigger: "account_mutation",
        routesConsidered: 1,
        succeeded: 1,
        deferred: 0,
        failed: 0,
        documentsProcessed: 2,
        localStateFailures: 0,
        routeUnavailableFailures: 0,
        peerAuthorityFailures: 0,
        catalogFailures: 0,
        peerGovernanceFailures: 0,
        deviceSyncFailures: 0,
        manifestRefreshFailures: 0,
        runtimeTaskFailures: 0,
        attemptTimeoutFailures: 0,
        accountSyncRoutes: 1,
        unresolvedAccountSyncDevices: 0,
        deviceSync: [
          {
            direction: "inbound",
            outcome: "completed",
            failureCode: null,
            byteCount: 512,
          },
        ],
      },
      a2: { state: "not_observed" },
    },
    failureDiagnostics: null,
    messageEntryCorrelation: messageEntryCorrelation(),
    productCanonicalCorrelation: productCanonicalCorrelation(),
    accountDevice: {
      backupResumed: true,
      pairedAccountExact: true,
      pairedDeviceDistinct: true,
      pairedRestartExact: true,
      pairedRootSeedAbsent: true,
      revokedFutureAuthoringRejected: true,
      revokedAttemptDisposition: "remote_sender_authority",
      activeOwnerContinued: true,
    },
    friendship: { acceptedOnA1A2B: true },
    messages: {
      onlinePaired: {
        deliveryToken: "a".repeat(16),
        packetToken: "b".repeat(16),
        exactlyOneArchiveEffect: true,
        initialSendAttemptObserved: true,
      },
      mailboxTruth: "embedded_recipient_offline_deferred",
    },
    relationshipControls: { ignoredPending: true, blockedIgnored: true },
    failure: null,
  };
}

function failureDiagnostic(overrides = {}) {
  return {
    clientId: "a1",
    diagnosticStatus: "available",
    diagnosticReason: "captured",
    networkState: "ready",
    networkFailure: null,
    aggregateState: "full",
    childState: "unavailable",
    startupFailureCode: null,
    mailboxState: "ready",
    ...overrides,
  };
}

function messageEntryCorrelation() {
  return {
    resetCount: 1,
    sealed: true,
    duplicateObserved: false,
    attemptToken: "6".repeat(16),
    ownerToken: "7".repeat(16),
    peerToken: "8".repeat(16),
    revisionToken: "9".repeat(16),
    oracle: {
      acceptedOnA1: true,
      acceptedOnA2: true,
      acceptedOnB: true,
      canonicalRowCount: 1,
      canonicalRowAccepted: true,
      profilePresent: true,
      profileNameMatchesExpected: true,
    },
    acceptedTab: { visible: true, selected: true },
    row: { accountScopedRowCount: 1, renderedNameObserved: true },
    action: {
      count: 1,
      visible: true,
      enabled: true,
      accessibleNameMatchesRenderedName: true,
    },
    click: { dispatched: true },
    handoff: {
      classicSelected: true,
      canvasObservationAvailable: false,
      canvasSelected: false,
      expectedTargetObserved: true,
      acceptedEligibility: true,
    },
    draft: { count: 1, visible: true, enabled: true },
    readyForOnlinePairedDm: true,
  };
}

function productCanonicalCorrelation() {
  return {
    resetCount: 1,
    sealed: true,
    attemptToken: "a".repeat(16),
    ownerToken: "b".repeat(16),
    peerToken: "c".repeat(16),
    observer: {
      evaluationToken: "d".repeat(16),
      enabled: true,
      terminal: true,
      finalizationCount: 1,
      observationCount: 2,
      overflow: false,
      disposition: "completed",
    },
    canonicalWitness: {
      commandOpened: true,
      fullPeerQueryEntered: true,
      exactPeopleOptionCount: 1,
      exactMessageOptionCount: 1,
      fallbackTitleMatches: true,
    },
    peopleState: {
      searchObserved: true,
      searchEmpty: true,
      acceptedTabVisible: true,
      acceptedTabSelected: true,
    },
    frontendCanonicalSawAcceptedPeer: true,
  };
}

function transientObserverResult() {
  return {
    evaluationId: 1,
    enabled: true,
    terminal: true,
    finalizationCount: 1,
    observationCount: 2,
    overflow: false,
    disposition: "completed",
  };
}
