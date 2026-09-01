import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";

import {
  assertBytesAbsentFromDirectory,
  assertSafeRuntimeRoot,
  assertLoopbackPortOwnedByJob,
  createRuntimeRoot,
  launchOwnedProcess,
  nullOnRetryableFailure,
  pollUntil,
  PollDeadlineError,
  prepareRuntimeClients,
  removeRuntimeRoot,
  rethrowIfOperationTimeout,
  RuntimeOperationTimeoutError,
  sanitizeMetadataCorrelationTrace,
  sanitizeRoomDetailCorrelationTrace,
  terminateOwnedProcess,
  withTimeout,
  writeSanitizedEvidence,
} from "./harness.mjs";
import { SPACE_PROJECTION_PROVENANCE_CODES } from "./room-detail-correlation.mjs";
import { sealGovernanceSyncCorrelationEvidence } from "./governance-sync-correlation.mjs";
import {
  captureSettledMetadataEvidence,
  createSettledMetadataRound,
  finalizeSettledMetadataEvidence,
  successfulDiagnosticObservation,
  successfulDObservation,
} from "./settled-metadata-evidence.mjs";

const owner = await createRuntimeRoot("hub-runtime-harness-test-");
const root = owner.path;
let child = null;

try {
  const clients = await prepareRuntimeClients(owner, ["a1", "a2", "b1", "c1"]);
  assert.equal(clients.length, 4);
  assert.equal(new Set(clients.map((client) => client.dataDir)).size, 4);
  assert.equal(new Set(clients.map((client) => client.webviewDir)).size, 4);
  assert.notEqual(clients[0].dataDir, clients[0].webviewDir);
  await assert.rejects(
    prepareRuntimeClients(owner, ["a1", "b1"]),
    /requires 3-5 clients/u,
  );
  await assert.rejects(
    prepareRuntimeClients(owner, ["a1", "a1", "b1"]),
    /ids must be unique/u,
  );
  await assert.rejects(
    withTimeout(new Promise(() => {}), 10, "operation timed out"),
    (error) =>
      error instanceof RuntimeOperationTimeoutError && error.message === "operation timed out",
  );
  assert.equal(await withTimeout(Promise.resolve("ready"), 1_000, "unexpected timeout"), "ready");
  await assert.rejects(
    pollUntil(() => new Promise(() => {}), {
      message: "poll operation timed out",
      timeoutMs: 20,
      intervalMs: 1,
    }),
    (error) =>
      error instanceof RuntimeOperationTimeoutError && error.message === "poll operation timed out",
  );
  await assert.rejects(
    pollUntil(() => null, {
      message: "poll deadline exhausted",
      timeoutMs: 20,
      intervalMs: 1,
    }),
    (error) =>
      error instanceof PollDeadlineError && error.message === "poll deadline exhausted",
  );
  const exhaustedRetryable = new Error("exhausted retryable poll operation");
  await assert.rejects(
    pollUntil(() => Promise.reject(exhaustedRetryable), {
      message: "retryable poll deadline",
      timeoutMs: 20,
      intervalMs: 1,
    }),
    (error) => error === exhaustedRetryable,
  );
  let pollAttempts = 0;
  assert.equal(
    await pollUntil(
      () => {
        pollAttempts += 1;
        if (pollAttempts === 1) throw new Error("retryable");
        return pollAttempts >= 3 ? "converged" : null;
      },
      { message: "poll failed", timeoutMs: 1_000, intervalMs: 1 },
    ),
    "converged",
  );
  let timeoutAttempts = 0;
  await assert.rejects(
    pollUntil(
      () => {
        timeoutAttempts += 1;
        throw new RuntimeOperationTimeoutError("terminal IPC timeout");
      },
      { message: "poll failed", timeoutMs: 1_000, intervalMs: 1 },
    ),
    /terminal IPC timeout/u,
  );
  assert.equal(timeoutAttempts, 1);
  let terminalAttempts = 0;
  await assert.rejects(
    pollUntil(
      () => {
        terminalAttempts += 1;
        throw new Error("terminal poll failure");
      },
      {
        message: "poll failed",
        timeoutMs: 1_000,
        intervalMs: 1,
        shouldRetryError: () => false,
      },
    ),
    /terminal poll failure/u,
  );
  assert.equal(terminalAttempts, 1);
  assert.equal(await nullOnRetryableFailure(Promise.reject(new Error("retryable"))), null);
  await assert.rejects(
    nullOnRetryableFailure(Promise.reject(new RuntimeOperationTimeoutError("terminal"))),
    /terminal/u,
  );
  assert.throws(
    () => rethrowIfOperationTimeout(new RuntimeOperationTimeoutError("history timeout")),
    /history timeout/u,
  );
  assert.doesNotThrow(() => rethrowIfOperationTimeout(new Error("retryable query")));
  assert.throws(() => assertSafeRuntimeRoot(os.tmpdir()), /cannot be the system temp root/u);

  const secretScanRoot = path.join(root, "secret-scan");
  await (await import("node:fs/promises")).mkdir(secretScanRoot);
  await (await import("node:fs/promises")).writeFile(path.join(secretScanRoot, "probe.bin"), "clean");
  for (const code of ["EBUSY", "EPERM"]) {
    let reads = 0;
    let delays = 0;
    await assert.doesNotReject(
      assertBytesAbsentFromDirectory(secretScanRoot, "secret-probe", {
        readFile: async () => {
          reads += 1;
          if (reads <= 2) {
            const error = new Error(code);
            error.code = code;
            throw error;
          }
          return Buffer.from("clean", "utf8");
        },
        delay: async (milliseconds) => {
          assert.equal(milliseconds, 100);
          delays += 1;
        },
      }),
    );
    assert.equal(reads, 3);
    assert.equal(delays, 2);
  }
  await assert.doesNotReject(
    assertBytesAbsentFromDirectory(secretScanRoot, "secret-probe", {
      readFile: async () => {
        const error = new Error("ENOENT");
        error.code = "ENOENT";
        throw error;
      },
    }),
  );
  await assert.rejects(
    assertBytesAbsentFromDirectory(secretScanRoot, "secret-probe", {
      readFile: async () => {
        const error = new Error("EBUSY");
        error.code = "EBUSY";
        throw error;
      },
      delay: async () => undefined,
      maxReadRetries: 1,
    }),
    (error) => error.message === "secret scan read retry exhausted" && !error.message.includes(root),
  );

  const evidencePath = path.join(root, "evidence", "trace.json");
  await writeSanitizedEvidence(
    evidencePath,
    {
      clients: clients.map(({ clientId, launches }) => ({ clientId, launches })),
      failureDiagnostics: [
        {
          clientId: "a2",
          failureStage: "membership",
          failureKind: "query_failed",
          aggregateRouteState: "routes_available",
          networkState: "error",
          networkFailure: "room_live",
          mailboxState: "ready",
          contentStorageDegraded: false,
          lastRefreshFailure: "room_live",
          lifecycleState: "locally_verified_stale",
          authorityState: "current",
          routes: {
            deliveryRoutes: 2,
            roomJoinBootstrapRoutes: 1,
            directOnlyPeers: 0,
            unresolvedDeliveryPeers: 1,
            manifestRefreshRoutes: 2,
            unresolvedManifestDevices: 0,
            accountSyncRoutes: 2,
            unresolvedAccountSyncDevices: 0,
            joinedSpacePeerRoutes: 3,
            staticContactRouteCandidates: 2,
            staticSameAccountDeviceRouteCandidates: 1,
          },
          delivery: {
            trigger: "recovery_coalesced",
            routesConsidered: 3,
            attempted: 2,
            delivered: 1,
            roomJoinRequestsPlanned: 1,
            roomJoinRequestsReady: 1,
            roomJoinRequestsTerminal: 0,
            roomJoinRequestsDeferred: 0,
            roomJoinRequestsAttempted: 1,
            roomJoinRequestsDelivered: 1,
            roomJoinRequestsFailed: 0,
            roomJoinRequestsMailboxAcknowledged: 0,
            roomJoinRequestsMailboxFailed: 0,
            exactBackoffWaiting: 1,
            representativeBackoffLane: "room_join_request",
            representativeBackoffAttemptCount: 2,
            representativeBackoffDeadline: "within_2_minutes",
            representativeFailureLane: "room_invite",
            representativeFailureStage: "connect",
            representativeFailureCode: 31,
            retainedFailureLane: "room_join_grant",
            retainedFailureStage: "receipt_settlement",
            retainedFailureCode: 41,
          },
          terminalGovernance: {
            trigger: "wake",
            recordsConsidered: 3,
            deferred: 1,
            backoffWaiting: 1,
            representativeBackoffLane: "outgoing",
            representativeBackoffAttemptCount: 2,
            representativeBackoffDeadline: "within_2_minutes",
            claimed: 2,
            casConflicts: 0,
            succeeded: 0,
            failed: 2,
            routeAuthorityFailed: 0,
            connectFailed: 1,
            sessionSyncAdmissionFailed: 0,
            receiptSettlementFailed: 1,
            timedOut: 0,
            taskFailed: 0,
            outgoingConsidered: 2,
            acceptanceConsidered: 1,
            outgoingTimedOut: 0,
            acceptanceTimedOut: 0,
            outgoingTaskFailed: 0,
            acceptanceTaskFailed: 0,
            outgoingFailureStage: "connect",
            outgoingFailureCode: 31,
            acceptanceFailureStage: "receipt_settlement",
            acceptanceFailureCode: 41,
            runtimeFailureCode: 7,
            retainedFailureKind: "driver",
            retainedFailureLane: "acceptance",
            retainedFailureStage: "receipt_settlement",
            retainedFailureCode: 51,
            peakConcurrency: 0,
          },
          roomSync: [
            {
              direction: "outbound",
              outcome: "retry_scheduled",
              retryReason: "retry_scheduled",
              failureCode: 122,
            },
          ],
          friendPacketRejections: [
            { failureFamily: "sender_authority" },
            { failureFamily: "transport_binding" },
          ],
        },
      ],
      complete: false,
    },
    { secretValues: ["not-present-probe"] },
  );
  assert.deepEqual(JSON.parse(await readFile(evidencePath, "utf8")), {
    clients: [
      { clientId: "a1", launches: 0 },
      { clientId: "a2", launches: 0 },
      { clientId: "b1", launches: 0 },
      { clientId: "c1", launches: 0 },
    ],
    failureDiagnostics: [
      {
        clientId: "a2",
        failureStage: "membership",
        failureKind: "query_failed",
        aggregateRouteState: "routes_available",
        networkState: "error",
        networkFailure: "room_live",
        mailboxState: "ready",
        contentStorageDegraded: false,
        lastRefreshFailure: "room_live",
        lifecycleState: "locally_verified_stale",
        authorityState: "current",
        routes: {
          deliveryRoutes: 2,
          roomJoinBootstrapRoutes: 1,
          directOnlyPeers: 0,
          unresolvedDeliveryPeers: 1,
          manifestRefreshRoutes: 2,
          unresolvedManifestDevices: 0,
            accountSyncRoutes: 2,
          unresolvedAccountSyncDevices: 0,
          joinedSpacePeerRoutes: 3,
          staticContactRouteCandidates: 2,
          staticSameAccountDeviceRouteCandidates: 1,
        },
        delivery: {
          trigger: "recovery_coalesced",
          routesConsidered: 3,
          attempted: 2,
          delivered: 1,
          roomJoinRequestsPlanned: 1,
          roomJoinRequestsReady: 1,
          roomJoinRequestsTerminal: 0,
          roomJoinRequestsDeferred: 0,
          roomJoinRequestsAttempted: 1,
          roomJoinRequestsDelivered: 1,
          roomJoinRequestsFailed: 0,
          roomJoinRequestsMailboxAcknowledged: 0,
          roomJoinRequestsMailboxFailed: 0,
          exactBackoffWaiting: 1,
          representativeBackoffLane: "room_join_request",
          representativeBackoffAttemptCount: 2,
          representativeBackoffDeadline: "within_2_minutes",
          representativeFailureLane: "room_invite",
          representativeFailureStage: "connect",
          representativeFailureCode: 31,
          retainedFailureLane: "room_join_grant",
          retainedFailureStage: "receipt_settlement",
          retainedFailureCode: 41,
        },
        terminalGovernance: {
          trigger: "wake",
          recordsConsidered: 3,
          deferred: 1,
          backoffWaiting: 1,
          representativeBackoffLane: "outgoing",
          representativeBackoffAttemptCount: 2,
          representativeBackoffDeadline: "within_2_minutes",
          claimed: 2,
          casConflicts: 0,
          succeeded: 0,
          failed: 2,
          routeAuthorityFailed: 0,
          connectFailed: 1,
          sessionSyncAdmissionFailed: 0,
          receiptSettlementFailed: 1,
          timedOut: 0,
          taskFailed: 0,
          outgoingConsidered: 2,
          acceptanceConsidered: 1,
          outgoingTimedOut: 0,
          acceptanceTimedOut: 0,
          outgoingTaskFailed: 0,
          acceptanceTaskFailed: 0,
          outgoingFailureStage: "connect",
          outgoingFailureCode: 31,
          acceptanceFailureStage: "receipt_settlement",
          acceptanceFailureCode: 41,
          runtimeFailureCode: 7,
          retainedFailureKind: "driver",
          retainedFailureLane: "acceptance",
          retainedFailureStage: "receipt_settlement",
          retainedFailureCode: 51,
          peakConcurrency: 0,
        },
        roomSync: [
          {
            direction: "outbound",
            outcome: "retry_scheduled",
            retryReason: "retry_scheduled",
            failureCode: 122,
          },
        ],
        friendPacketRejections: [
          { failureFamily: "sender_authority" },
          { failureFamily: "transport_binding" },
        ],
      },
    ],
    complete: false,
  });
  const serializedEvidence = await readFile(evidencePath, "utf8");
  for (const probe of ["account-probe", "endpoint-probe", "C:\\probe-path", "backend-probe"]) {
    assert.equal(serializedEvidence.includes(probe), false, `serialized evidence retained ${probe}`);
  }
  for (const terminalGovernance of [
    { retainedFailureKind: "timed_out", retainedFailureLane: "outgoing" },
    { retainedFailureKind: "task_failed", retainedFailureLane: "acceptance" },
    { retainedFailureKind: "runtime", retainedFailureCode: 7 },
  ]) {
    await assert.doesNotReject(
      writeSanitizedEvidence(
        evidencePath,
        { failureDiagnostics: [{ clientId: "a2", terminalGovernance }] },
        { secretValues: ["not-present-probe"] },
      ),
    );
  }
  for (const accountSync of [
    { state: "query_failed", code: "backend_unavailable" },
    { state: "not_observed" },
    { state: "invalid_shape" },
    {
      state: "observed",
      trigger: "account_mutation",
      routesConsidered: 3,
      succeeded: 1,
      deferred: 1,
      failed: 1,
      failureClasses: {
        localStateFailures: 0,
        routeUnavailableFailures: 1,
        peerAuthorityFailures: 0,
        catalogFailures: 0,
        peerGovernanceFailures: 0,
        deviceSyncFailures: 0,
        manifestRefreshFailures: 0,
        runtimeTaskFailures: 0,
        attemptTimeoutFailures: 0,
      },
      lastCatalogFailure: "catalog_unavailable",
      lastDeviceSyncFailure: "sync_failed",
      routes: {
        deliveryRoutes: 2,
        roomJoinBootstrapRoutes: 1,
        directOnlyPeers: 0,
        unresolvedDeliveryPeers: 1,
        manifestRefreshRoutes: 2,
        unresolvedManifestDevices: 0,
        accountSyncRoutes: 2,
        unresolvedAccountSyncDevices: 0,
        joinedSpacePeerRoutes: 3,
        staticContactRouteCandidates: 2,
        staticSameAccountDeviceRouteCandidates: 1,
      },
    },
  ]) {
    await assert.doesNotReject(
      writeSanitizedEvidence(
        evidencePath,
        { failureDiagnostics: [{ clientId: "a2", accountSync }] },
        { secretValues: ["not-present-probe"] },
      ),
    );
  }
  for (const accountSync of [
    { state: "query_failed" },
    { state: "not_observed", code: "backend_unavailable" },
    {
      state: "observed",
      trigger: "account_mutation",
      routesConsidered: 0,
      succeeded: 0,
      deferred: 0,
      failed: 0,
      failureClasses: {},
    },
    {
      state: "observed",
      trigger: "account_mutation",
      routesConsidered: 4_294_967_296,
      succeeded: 0,
      deferred: 0,
      failed: 0,
      failureClasses: {
        localStateFailures: 0,
        routeUnavailableFailures: 0,
        peerAuthorityFailures: 0,
        catalogFailures: 0,
        peerGovernanceFailures: 0,
        deviceSyncFailures: 0,
        manifestRefreshFailures: 0,
        runtimeTaskFailures: 0,
        attemptTimeoutFailures: 0,
      },
      unexpected: 1,
    },
  ]) {
    await assert.rejects(
      writeSanitizedEvidence(
        evidencePath,
        { failureDiagnostics: [{ clientId: "a2", accountSync }] },
        { secretValues: ["not-present-probe"] },
      ),
    );
  }
  const roomLive = {
    connectedWorkers: 1,
    selectedExternalPeers: 2,
    selectedExternalRooms: 3,
    prewarmRuns: 4,
    prewarmRoomsConsidered: 5,
    prewarmDirectoryCandidates: 6,
    prewarmRetryIneligible: 7,
    prewarmDirectoryPeers: 8,
    prewarmDirectoryFailures: 9,
    prewarmDirectoryFailure: "provider_invalid_authority_binding",
    prewarmDialReady: 8,
    prewarmDialPending: 9,
    prewarmTargets: 10,
    prewarmEnsureOk: 11,
    prewarmEnsureFail: 12,
    prewarmSelectionOk: 13,
    prewarmSelectionFail: 14,
    renewalTicks: 15,
    renewalImmediateRuns: 16,
    renewalEligibleRooms: 17,
    renewalAuthorOk: 18,
    renewalAuthorFail: 19,
    renewalEnqueueOk: 20,
    renewalEnqueueFull: 21,
    renewalEnqueueClosed: 22,
    renewalSendOk: 23,
    renewalSendNoSession: 24,
    renewalSendTargetChanged: 25,
    renewalSendNetworkFail: 26,
    prewarmReady: true,
  };
  await assert.doesNotReject(
    writeSanitizedEvidence(
      evidencePath,
      { failureDiagnostics: [{ clientId: "a2", roomLive }] },
      { secretValues: ["not-present-probe"] },
    ),
  );
  await assert.doesNotReject(
    writeSanitizedEvidence(
      evidencePath,
      {
        failureDiagnostics: [
          { clientId: "a2", roomLive: { ...roomLive, prewarmDirectoryFailure: null } },
        ],
      },
      { secretValues: ["not-present-probe"] },
    ),
  );
  const { prewarmDialPending, ...roomLiveWithoutRequiredKey } = roomLive;
  for (const invalidRoomLive of [
    { ...roomLive, unexpected: 0 },
    roomLiveWithoutRequiredKey,
    { ...roomLive, prewarmDirectoryFailures: 4_294_967_296 },
    { ...roomLive, prewarmReady: 1 },
    { ...roomLive, prewarmDirectoryFailure: "provider_lifecycle" },
    { ...roomLive, prewarmDirectoryFailure: "raw_internal_error" },
  ]) {
    await assert.rejects(
      writeSanitizedEvidence(
        evidencePath,
        { failureDiagnostics: [{ clientId: "a2", roomLive: invalidRoomLive }] },
        { secretValues: ["not-present-probe"] },
      ),
    );
  }
  const siblingBootstrap = [
    {
      direction: "outbound",
      outcome: "retry_scheduled",
      retryReason: "retry_scheduled",
      failureCode: 17,
    },
  ];
  await assert.doesNotReject(
    writeSanitizedEvidence(
      evidencePath,
      { failureDiagnostics: [{ clientId: "a2", siblingBootstrap }] },
      { secretValues: ["not-present-probe"] },
    ),
  );
  for (const invalidSiblingBootstrap of [
    {},
    [{ direction: "outbound", status: "ready" }],
    [{ direction: "outbound", raw: "internal-message" }],
    [{ failureCode: 65_536 }],
    Array.from({ length: 9 }, () => ({ outcome: "completed" })),
  ]) {
    await assert.rejects(
      writeSanitizedEvidence(
        evidencePath,
        {
          failureDiagnostics: [
            { clientId: "a2", siblingBootstrap: invalidSiblingBootstrap },
          ],
        },
        { secretValues: ["not-present-probe"] },
      ),
    );
  }
  const headReannouncements = [
    { outcome: "no_selected_session", attempted: 0 },
    { outcome: "sent", attempted: 2 },
  ];
  await assert.doesNotReject(
    writeSanitizedEvidence(
      evidencePath,
      { failureDiagnostics: [{ clientId: "a2", headReannouncements }] },
      { secretValues: ["not-present-probe"] },
    ),
  );
  for (const invalidHeadReannouncements of [
    [{ outcome: "unknown", attempted: 0 }],
    [{ outcome: "sent", attempted: 5 }],
    [{ outcome: "sent" }],
    Array.from({ length: 17 }, () => ({ outcome: "sent", attempted: 1 })),
  ]) {
    await assert.rejects(
      writeSanitizedEvidence(
        evidencePath,
        {
          failureDiagnostics: [
            { clientId: "a2", headReannouncements: invalidHeadReannouncements },
          ],
        },
        { secretValues: ["not-present-probe"] },
      ),
    );
  }
  await assert.rejects(
    writeSanitizedEvidence(
      evidencePath,
      { attempted: 1 },
      { secretValues: ["not-present-probe"] },
    ),
  );
  await assert.rejects(
    writeSanitizedEvidence(
      evidencePath,
      { failureDiagnostics: [{ clientId: "a2", attempted: 1 }] },
      { secretValues: ["not-present-probe"] },
    ),
  );
  await assert.rejects(
    writeSanitizedEvidence(
      evidencePath,
      { seedWords: ["never"] },
      { secretValues: ["not-present-probe"] },
    ),
    /forbidden/u,
  );
  await assert.rejects(
    writeSanitizedEvidence(
      evidencePath,
      { status: "secret-value" },
      { secretValues: ["secret-value"] },
    ),
    /contains a secret probe/u,
  );
  for (const invalidEvidence of [
    { failureDiagnostics: [{ clientId: "a2", accountId: "account-probe" }] },
    { failureDiagnostics: [{ clientId: "a2", deviceId: "device-probe" }] },
    { failureDiagnostics: [{ clientId: "a2", roomId: "room-probe" }] },
    { failureDiagnostics: [{ clientId: "a2", channelId: "channel-probe" }] },
    { failureDiagnostics: [{ clientId: "a2", messageId: "message-probe" }] },
    { failureDiagnostics: [{ clientId: "a2", endpointId: "endpoint-probe" }] },
    { failureDiagnostics: [{ clientId: "a2", address: "127.0.0.1" }] },
    { failureDiagnostics: [{ clientId: "a2", outputPath: "C:\\probe-path" }] },
    { failureDiagnostics: [{ clientId: "a2", backendError: "backend-probe" }] },
    { failureDiagnostics: [{ client_id: "identity-alias-probe" }] },
  ]) {
    await assert.rejects(
      writeSanitizedEvidence(evidencePath, invalidEvidence, { secretValues: ["not-present-probe"] }),
      /forbidden/u,
    );
  }

  const rawMetadataTrace = {
    capacity: 128,
    dropped: "0",
    highWater: "2",
    events: [metadataEvent("1"), metadataEvent("2")],
  };
  const attemptHighWater = ["A1", "A2", "B", "C"].map((clientLabel) => ({
    clientLabel,
    attemptHighWater: "1",
  }));
  const settledRound = createSettledMetadataRound({
    roundOrdinal: 3,
    participantStates: ["A1", "A2", "B", "C"].map((clientLabel, index) => ({
      clientLabel,
      state: {
        revision: String(index + 1),
        channels: [{ channelId: "default" }, { channelId: "second" }],
        messages: [],
      },
    })),
    defaultChannelId: "default",
    secondChannelId: "second",
    detailAttemptHighWater: attemptHighWater,
  });
  const metadataCapture = await captureSettledMetadataEvidence({
    settledRound,
    readDetailAttemptHighWater: () => attemptHighWater,
    captureDiagnostic: (clientLabel) => {
      const trace = sanitizeMetadataCorrelationTrace(rawMetadataTrace, clientLabel);
      return successfulDiagnosticObservation({ clientLabel, trace });
    },
  });
  const metadataCorrelation = finalizeSettledMetadataEvidence({
    capture: metadataCapture,
    finalDetailAttemptHighWater: attemptHighWater,
    metadataOnly: true,
    dObservation: successfulDObservation(),
  });
  assert.equal(metadataCorrelation.diagnosticObservations[2].trace.events[0].clientLabel, "B");
  assert.equal(metadataCorrelation.diagnosticObservations[2].trace.events[1].eventSequence, "2");
  await writeSanitizedEvidence(
    evidencePath,
    {
      execution: {
        sourceSha: "1".repeat(40),
        binarySha256: "2".repeat(64),
        harnessSha256: "3".repeat(64),
        runtimeHarnessSha256: "4".repeat(64),
        roomDetailCorrelationSha256: "5".repeat(64),
        terminalStopSha256: "6".repeat(64),
        canonicalBackendErrorSha256: "7".repeat(64),
        settledMetadataEvidenceSha256: "8".repeat(64),
        firstMessageCorrelationSha256: "9".repeat(64),
        firstMessageRustCorrelationSha256: "a".repeat(64),
        platform: process.platform,
        profile: "debug",
        worktreeState: "dirty",
        manualRetryCount: 0,
        isolatedClients: true,
        teardownStatus: "complete",
        processLeak: false,
      },
      metadataCorrelation,
      governanceSyncCorrelation: sealGovernanceSyncCorrelationEvidence({
        targetRoomPseudonym: "0102030405060708",
        boundaries: {
          ownerPreClickHighWater: "1",
          memberPreClickHighWater: "1",
          memberPostCommitHighWater: "1",
        },
        owner: {
          capacity: 128,
          dropped: "0",
          highWater: "1",
          retainedLowWater: "1",
          events: [],
        },
        member: {
          capacity: 128,
          dropped: "0",
          highWater: "1",
          retainedLowWater: "1",
          events: [],
        },
      }),
    },
    { secretValues: ["not-present-probe"] },
  );
  await assert.rejects(
    writeSanitizedEvidence(
      evidencePath,
      {
        metadataCorrelation: {
          ...metadataCorrelation,
          diagnosticObservations: metadataCorrelation.diagnosticObservations.map((observation) =>
            observation.clientLabel === "B"
              ? {
                ...observation,
                trace: {
                  ...observation.trace,
                  events: [{ ...observation.trace.events[0], roomPseudonym: "raw-room-id" }],
                },
              }
              : observation
          ),
        },
      },
      { secretValues: ["not-present-probe"] },
    ),
  );
  await assert.rejects(
    writeSanitizedEvidence(
      evidencePath,
      {
        metadataCorrelation: {
          ...metadataCorrelation,
          diagnosticObservations: metadataCorrelation.diagnosticObservations.map(
            (observation, index) => index === 0
              ? { ...observation, rawError: "secret-value" }
              : observation,
          ),
        },
      },
      { secretValues: ["not-present-probe"] },
    ),
    /shape is invalid/u,
  );
  const roomDetailCorrelation = sanitizeRoomDetailCorrelationTrace({
    capacity: 128,
    dropped: "0",
    expectedScopes: [
      { clientLabel: "A1", expectedRoomState: "installed_required" },
      { clientLabel: "A2", expectedRoomState: "installed_required" },
      { clientLabel: "B", expectedRoomState: "installed_required" },
      { clientLabel: "C", expectedRoomState: "installed_required" },
      { clientLabel: "D", expectedRoomState: "absent_expected" },
    ],
    firstFailure: null,
    terminalFailure: null,
    clientSummaries: ["A1", "A2", "B", "C", "D"].map((clientLabel) => ({
      clientLabel,
      expectedRoomState: clientLabel === "D" ? "absent_expected" : "installed_required",
      totalAttempts: "0",
      attemptsSaturated: false,
      correlationStatus: clientLabel === "D" ? "expected_absence" : "unavailable",
      firstSpaceProjectionFailure: null,
      lastSpaceProjectionFailure: null,
      countsByClosedVariant: SPACE_PROJECTION_PROVENANCE_CODES.map((provenance) => ({
        provenance,
        count: "0",
      })),
      lastSuccessAttemptOrdinal: null,
      droppedGeneralEvents: "0",
      expectedAbsenceObserved: false,
    })),
    selectedBranch: "SP-G",
    events: [],
  });
  await writeSanitizedEvidence(
    evidencePath,
    { roomDetailCorrelation },
    { secretValues: ["not-present-probe"] },
  );
  await assert.rejects(
    writeSanitizedEvidence(
      evidencePath,
      { roomDetailCorrelation: { ...roomDetailCorrelation, rawError: "secret-value" } },
      { secretValues: ["not-present-probe"] },
    ),
    /shape is invalid/u,
  );
  await assert.rejects(
    writeSanitizedEvidence(
      evidencePath,
      { unexpectedContainer: { status: "passed" } },
      { secretValues: ["not-present-probe"] },
    ),
    /container is not approved/u,
  );
  for (const invalidDiagnosticContainer of [
    { routes: { deliveryRoutes: 1 } },
    { delivery: { trigger: "startup" } },
    { terminalGovernance: { trigger: "wake" } },
    { failureDiagnostics: [{ clientId: "a2", routes: [] }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: [] }] },
    { failureDiagnostics: [{ clientId: "a2", terminalGovernance: [] }] },
    { failureDiagnostics: [{ clientId: "a2", routes: { deliveryRoutes: {} } }] },
    { failureDiagnostics: [{ clientId: "a2", routes: { deliveryRoutes: [] } }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: { routesConsidered: {} } }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: { routesConsidered: [] } }] },
    { failureDiagnostics: [{ clientId: "a2", terminalGovernance: { recordsConsidered: {} } }] },
    { failureDiagnostics: [{ clientId: "a2", terminalGovernance: { recordsConsidered: [] } }] },
  ]) {
    await assert.rejects(
      writeSanitizedEvidence(
        evidencePath,
        invalidDiagnosticContainer,
        { secretValues: ["not-present-probe"] },
      ),
    );
  }
  const nullPrototypeRoutes = Object.assign(Object.create(null), { deliveryRoutes: 1 });
  const customPrototypeDelivery = Object.assign(Object.create({ inherited: true }), {
    trigger: "startup",
  });
  const customPrototypeTerminalGovernance = Object.assign(Object.create({ inherited: true }), {
    trigger: "wake",
  });
  for (const diagnosticObject of [
    { failureDiagnostics: [{ clientId: "a2", routes: nullPrototypeRoutes }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: customPrototypeDelivery }] },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: customPrototypeTerminalGovernance },
      ],
    },
  ]) {
    await assert.rejects(
      writeSanitizedEvidence(
        evidencePath,
        diagnosticObject,
        { secretValues: ["not-present-probe"] },
      ),
      /plain diagnostic object/u,
    );
  }
  const sparseSteps = new Array(1);
  await assert.rejects(
    writeSanitizedEvidence(
      evidencePath,
      { steps: sparseSteps, complete: false },
      { secretValues: ["not-present-probe"] },
    ),
    /sparse array is not approved/u,
  );
  for (const invalidEvidence of [
    { failureFamily: "carrier" },
    { failureDiagnostics: [{ clientId: "a2", failureFamily: "carrier" }] },
    { failureDiagnostics: [{ clientId: "a2", aggregateRouteState: "routes_other" }] },
    { failureDiagnostics: [{ clientId: "a2", networkState: "unknown" }] },
    { failureDiagnostics: [{ clientId: "a2", networkFailure: "invalid-code" }] },
    { failureDiagnostics: [{ clientId: "a2", mailboxState: "unknown" }] },
    { failureDiagnostics: [{ clientId: "a2", contentStorageDegraded: "false" }] },
    { failureDiagnostics: [{ clientId: "a2", lastRefreshFailure: "invalid-code" }] },
    { failureDiagnostics: [{ clientId: "a2", failureStage: "unknown" }] },
    { failureDiagnostics: [{ clientId: "a2", failureKind: "unknown" }] },
    { failureDiagnostics: [{ clientId: "a2", lifecycleState: "unknown" }] },
    { failureDiagnostics: [{ clientId: "a2", authorityState: "unknown" }] },
    { failureDiagnostics: [{ clientId: "a2", roomSync: [{ direction: "sideways" }] }] },
    { failureDiagnostics: [{ clientId: "a2", roomSync: [{ outcome: "unknown" }] }] },
    { failureDiagnostics: [{ clientId: "a2", roomSync: [{ retryReason: "unknown" }] }] },
    { failureDiagnostics: [{ clientId: "a2", roomSync: [{ failureCode: "122" }] }] },
    { failureDiagnostics: [{ clientId: "a2", roomSync: [{ failureCode: -1 }] }] },
    { failureDiagnostics: [{ clientId: "a2", roomSync: [{ failureCode: 65_536 }] }] },
    {
      failureDiagnostics: [
        { clientId: "a2", roomSync: [{ direction: "outbound", status: "ready" }] },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", friendPacketRejections: [{ failureFamily: "unknown" }] },
      ],
    },
    {
      failureDiagnostics: [
        {
          clientId: "a2",
          friendPacketRejections: [{ failureFamily: "carrier", outcome: "rejected" }],
        },
      ],
    },
    {
      failureDiagnostics: [
        {
          clientId: "a2",
          friendPacketRejections: Array.from({ length: 9 }, () => ({
            failureFamily: "payload",
          })),
        },
      ],
    },
    { failureDiagnostics: [{ clientId: "a2", routes: { unknownRouteCount: 1 } }] },
    { failureDiagnostics: [{ clientId: "a2", routes: { deliveryRoutes: 65_536 } }] },
    { failureDiagnostics: [{ clientId: "a2", routes: { staticContactRouteCandidates: 65_536 } }] },
    { failureDiagnostics: [{ clientId: "a2", routes: { staticSameAccountDeviceRouteCandidates: 65_536 } }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: { routesConsidered: 4_294_967_296 } }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: { exactBackoffWaiting: 4_294_967_296 } }] },
    {
      failureDiagnostics: [
        { clientId: "a2", delivery: { representativeBackoffAttemptCount: 4_294_967_296 } },
      ],
    },
    { failureDiagnostics: [{ clientId: "a2", delivery: { representativeFailureCode: 0 } }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: { retainedFailureCode: 65_536 } }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: { representativeBackoffLane: "control" } }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: { representativeFailureStage: "transport" } }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: { representativeBackoffDeadline: "soon" } }] },
    {
      failureDiagnostics: [
        { clientId: "a2", delivery: { representativeBackoffLane: "room_join_request" } },
      ],
    },
    {
      failureDiagnostics: [
        {
          clientId: "a2",
          delivery: {
            representativeFailureLane: "room_invite",
            representativeFailureStage: "connect",
          },
        },
      ],
    },
    {
      failureDiagnostics: [
        {
          clientId: "a2",
          delivery: {
            retainedFailureLane: "room_join_grant",
            retainedFailureCode: 41,
          },
        },
      ],
    },
    { failureDiagnostics: [{ clientId: "a2", delivery: { exactBackoffWaiting: {} } }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: { retainedFailureLane: [] } }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: { unknownCounter: 1 } }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: { success: true } }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: { trigger: "unknown" } }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: { accountId: "account-probe" } }] },
    { failureDiagnostics: [{ clientId: "a2", delivery: { secretKey: "secret-probe" } }] },
    { failureDiagnostics: [{ clientId: "a2", terminalGovernance: { unknownCounter: 1 } }] },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { recordsConsidered: 4_294_967_296 } },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { peakConcurrency: 65_536 } },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { outgoingFailureCode: 0 } },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { outgoingFailureCode: 65_536 } },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { runtimeFailureCode: 0 } },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { runtimeFailureCode: 8 } },
      ],
    },
    { failureDiagnostics: [{ clientId: "a2", terminalGovernance: { trigger: "recovery_coalesced" } }] },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { outgoingFailureStage: "transport" } },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { outgoingFailureStage: "connect" } },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { outgoingFailureCode: 31 } },
      ],
    },
    {
      failureDiagnostics: [
        {
          clientId: "a2",
          terminalGovernance: { acceptanceFailureStage: "receipt_settlement" },
        },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { acceptanceFailureCode: 41 } },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { backoffWaiting: 4_294_967_296 } },
      ],
    },
    {
      failureDiagnostics: [
        {
          clientId: "a2",
          terminalGovernance: { representativeBackoffAttemptCount: 4_294_967_296 },
        },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { representativeBackoffLane: "control" } },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { representativeBackoffDeadline: "soon" } },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { representativeBackoffLane: "outgoing" } },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { backoffWaiting: 1 } },
      ],
    },
    {
      failureDiagnostics: [
        {
          clientId: "a2",
          terminalGovernance: {
            deferred: 0,
            backoffWaiting: 1,
            representativeBackoffLane: "outgoing",
            representativeBackoffAttemptCount: 2,
            representativeBackoffDeadline: "within_2_minutes",
          },
        },
      ],
    },
    {
      failureDiagnostics: [
        {
          clientId: "a2",
          terminalGovernance: {
            backoffWaiting: 0,
            representativeBackoffLane: "outgoing",
            representativeBackoffAttemptCount: 2,
            representativeBackoffDeadline: "within_2_minutes",
          },
        },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { retainedFailureLane: "outgoing" } },
      ],
    },
    {
      failureDiagnostics: [
        {
          clientId: "a2",
          terminalGovernance: {
            retainedFailureKind: "driver",
            retainedFailureLane: "outgoing",
            retainedFailureStage: "connect",
          },
        },
      ],
    },
    {
      failureDiagnostics: [
        {
          clientId: "a2",
          terminalGovernance: {
            retainedFailureKind: "timed_out",
            retainedFailureLane: "acceptance",
            retainedFailureCode: 31,
          },
        },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { retainedFailureKind: "task_failed" } },
      ],
    },
    {
      failureDiagnostics: [
        {
          clientId: "a2",
          terminalGovernance: {
            retainedFailureKind: "runtime",
            retainedFailureLane: "outgoing",
            retainedFailureCode: 7,
          },
        },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { retainedFailureKind: "runtime" } },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { retainedFailureKind: "transport" } },
      ],
    },
    {
      failureDiagnostics: [
        {
          clientId: "a2",
          terminalGovernance: {
            retainedFailureKind: "runtime",
            retainedFailureCode: 0,
          },
        },
      ],
    },
    {
      failureDiagnostics: [
        {
          clientId: "a2",
          terminalGovernance: {
            retainedFailureKind: "runtime",
            retainedFailureCode: 8,
          },
        },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { retainedFailureKind: [] } },
      ],
    },
    { failureDiagnostics: [{ clientId: "a2", terminalGovernance: { success: true } }] },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { accountId: "account-probe" } },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { secretKey: "secret-probe" } },
      ],
    },
    {
      failureDiagnostics: [
        { clientId: "a2", terminalGovernance: { nested: { failed: 1 } } },
      ],
    },
  ]) {
    await assert.rejects(
      writeSanitizedEvidence(evidencePath, invalidEvidence, { secretValues: ["not-present-probe"] }),
    );
  }

  const grandchildPidPath = path.join(root, "grandchild.pid");
  const parentScript = [
    'const { spawn } = require("node:child_process");',
    'const { writeFileSync } = require("node:fs");',
    'const { createServer } = require("node:net");',
    'const child = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore", windowsHide: true });',
    `createServer().listen(0, "127.0.0.1", function () { writeFileSync(${JSON.stringify(grandchildPidPath)}, JSON.stringify({ grandchildPid: child.pid, port: this.address().port })); });`,
  ].join(" ");
  const owned = await launchOwnedProcess({
    executable: process.execPath,
    argv: ["-e", parentScript],
  });
  child = owned.child;
  assert.ok(owned.appPid > 0);
  const listener = JSON.parse(await waitForFile(grandchildPidPath));
  const grandchildPid = listener.grandchildPid;
  assert.ok(Number.isInteger(grandchildPid) && grandchildPid > 0);
  const ownershipTarget = process.platform === "linux" ? owned.appPid : owned.jobName;
  assertLoopbackPortOwnedByJob(listener.port, ownershipTarget);
  assert.throws(
    () =>
      assertLoopbackPortOwnedByJob(
        listener.port,
        process.platform === "linux" ? process.pid : "HubRuntime-not-owned",
      ),
    /ownership failed/u,
  );
  await terminateOwnedProcess(child, "ownership probe");
  await terminateOwnedProcess(child, "ownership probe");
  assert.notEqual(child.signalCode, null);
  await assertProcessGone(owned.appPid);
  await assertProcessGone(grandchildPid);

  process.stdout.write("Runtime harness self-test passed\n");
} finally {
  if (child !== null) {
    await terminateOwnedProcess(child, "ownership probe cleanup").catch(() => undefined);
  }
  await removeRuntimeRoot(owner);
}

function metadataEvent(sequence) {
  return {
    eventSequence: sequence,
    relativeTimeBucket: 1,
    clientLabel: null,
    roomPseudonym: "0102030405060708",
    metadataOperationPseudonym: null,
    metadataHeadPseudonym: "1112131415161718",
    channelMetadataGenerationOrRevision: "2",
    localRoomRevision: "2",
    remoteAdvertisedRoomRevision: null,
    accountManifestGeneration: "1",
    canonicalRouteGeneration: "3",
    canonicalRouteDigestPrefix: "2122232425262728",
    canonicalRouteExpiryBucket: 9,
    scopedProviderSequence: "4",
    scopedRouteMatchesCanonical: true,
    lifecycleStateBefore: "locally_verified_stale",
    lifecycleTransition: "catch_up_attempt_started",
    lifecycleStateAfter: "catching_up",
    selectionTrigger: "reconcile",
    candidateCount: 1,
    candidateDisposition: "selected",
    selectedCandidatePseudonym: "3132333435363738",
    workerState: "selected",
    sessionState: "starting",
    connectOutcome: "connected",
    alpnOutcome: "accepted",
    hubAuthorizationOutcome: "authorized",
    authorityConflictVariant: null,
    joinedLifecycleAttemptPseudonym: null,
    roomSyncSessionPseudonym: null,
    invalidationScope: null,
    sourceInvalidationSequence: null,
    roomSyncWorkIdPseudonym: "4142434445464748",
    roomSyncTrigger: "joined_lifecycle",
    roomSyncOutcome: "progress",
    metadataHeadSeen: true,
    metadataChangeSeen: true,
    metadataCommitOutcome: "committed",
    projectionInvalidationOutcome: "published",
    visibleChannelCount: 2,
  };
}

async function waitForFile(file) {
  const deadline = Date.now() + 5_000;
  while (Date.now() < deadline) {
    try {
      return await readFile(file, "utf8");
    } catch (error) {
      if (error?.code !== "ENOENT") throw error;
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(`timed out waiting for ${file}`);
}

async function assertProcessGone(pid) {
  const deadline = Date.now() + 5_000;
  while (Date.now() < deadline) {
    try {
      process.kill(pid, 0);
    } catch (error) {
      if (error?.code === "ESRCH") return;
      throw error;
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  assert.fail(`owned job process ${pid} is still running`);
}
