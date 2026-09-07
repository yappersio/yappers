import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { access, mkdir, readFile, rm } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

import {
  assertBytesAbsentFromDirectory,
  createRuntimeRoot,
  launchDesktopClient,
  launchDesktopClients,
  pollUntil,
  prepareRuntimeClients,
  removeRuntimeRoot,
  rethrowIfOperationTimeout,
  sanitizeMetadataCorrelationTrace,
  stopDesktopClient,
  withTimeout,
  writeSanitizedEvidence,
} from "./runtime/harness.mjs";
import {
  captureLinuxVaultBaseline,
  restoreLinuxVaultBaseline,
} from "./runtime/linux-vault.mjs";
import {
  CanonicalQueryError,
  classifyCanonicalBackendError,
} from "./runtime/canonical-backend-error.mjs";
import { createRoomDetailCorrelationTrace } from "./runtime/room-detail-correlation.mjs";
import {
  captureSummaryOnly,
  isTerminalRoundOutcome,
  isTypedCanonicalDetailBackendUnavailable,
  MetadataTerminalQueryError,
  settleOwnedQueryRound,
  terminalStopEnabled,
} from "./runtime/metadata-terminal-stop.mjs";
import {
  captureSettledMetadataEvidence,
  convergenceReturnValue,
  convergedRoundFromStateResults,
  createSettledMetadataRound,
  finalizeSettledMetadataEvidence,
  successfulDiagnosticObservation,
  successfulDObservation,
  unavailableDiagnosticObservation,
  unavailableDObservation,
} from "./runtime/settled-metadata-evidence.mjs";
import {
  buildUnavailableFirstMessageCorrelationEvidence,
  buildFirstMessageCorrelationEvidence,
  createFirstMessageBindings,
  isRetryableFirstMessageQueryError,
  settleFirstMessageQueryPresence,
} from "./runtime/first-message-correlation.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const targetRoot = path.join(repoRoot, "target");
const firstMessageOnly = process.env.HUB_SPACES_FIRST_MESSAGE_ONLY === "1";
const firstMessageCorrelationEnabled =
  firstMessageOnly || process.env.HUB_SPACES_FIRST_MESSAGE_CORRELATION === "1";
const artifacts = path.join(
  targetRoot,
  firstMessageOnly ? "first-message-propagation-runtime" : "desktop-spaces-runtime-smoke",
);
const evidenceFile = firstMessageOnly
  ? path.join(targetRoot, "probe-evidence", "first-message-propagation-correlation.json")
  : path.join(artifacts, "evidence.json");
const desktopExecutable =
  process.env.HUB_DESKTOP_EXE ??
  (process.platform === "win32"
    ? path.join(targetRoot, "release", "hub-desktop.exe")
    : path.join(targetRoot, "debug", "hub-desktop"));
const startupTimeoutMs = 60_000;
const invokeTimeoutMs = 60_000;
const workflowTimeoutMs = parseWorkflowTimeout(process.env.HUB_SPACES_WORKFLOW_TIMEOUT_MS);
const metadataOnly = process.env.HUB_SPACES_METADATA_ONLY === "1";
assert.equal(
  metadataOnly && firstMessageOnly,
  false,
  "metadata-only and first-message-only modes are mutually exclusive",
);
const clientIds = ["owner-a1", "owner-a2", "member-b1", "member-c1", "invitee-d1"];
const roomDetailClientLabels = new Map([
  ["owner-a1", "A1"],
  ["owner-a2", "A2"],
  ["member-b1", "B"],
  ["member-c1", "C"],
  ["invitee-d1", "D"],
]);
const canonicalBackendCodes = new Set([
  "backend_unavailable",
  "invalid_space_cursor",
  "space_access_denied",
  "space_authority_unavailable",
  "space_channel_not_found",
  "space_history_unavailable",
  "space_not_found",
  "space_page_limit_invalid",
]);

class SecretRegistry {
  #records = [];

  add(value, ephemeral) {
    assert.equal(typeof value, "string");
    assert.ok(value.length > 0, "secret registry rejected empty value");
    this.#records.push({ value, ephemeral });
  }

  values() {
    const values = [...new Set(this.#records.map(({ value }) => value))];
    return values.length > 0 ? values : ["runtime-secret-registry-empty-probe"];
  }

  ephemeralValues() {
    return [...new Set(this.#records.filter(({ ephemeral }) => ephemeral).map(({ value }) => value))];
  }

  clear() {
    for (const record of this.#records) record.value = "";
    this.#records.length = 0;
  }
}

const roomLiveDiagnosticCountKeys = [
  "connectedWorkers",
  "selectedExternalPeers",
  "selectedExternalRooms",
  "prewarmRoomsConsidered",
  "prewarmDirectoryCandidates",
  "prewarmRetryIneligible",
  "prewarmDirectoryPeers",
  "prewarmDirectoryFailures",
  "prewarmDialReady",
  "prewarmDialPending",
  "prewarmRuns",
  "prewarmTargets",
  "prewarmEnsureOk",
  "prewarmEnsureFail",
  "prewarmSelectionOk",
  "prewarmSelectionFail",
  "renewalTicks",
  "renewalImmediateRuns",
  "renewalEligibleRooms",
  "renewalAuthorOk",
  "renewalAuthorFail",
  "renewalEnqueueOk",
  "renewalEnqueueFull",
  "renewalEnqueueClosed",
  "renewalSendOk",
  "renewalSendNoSession",
  "renewalSendTargetChanged",
  "renewalSendNetworkFail",
];
const roomLiveDirectoryFailures = new Set([
  "snapshot_changed",
  "invalid_evidence",
  "clock_overflow",
  "store",
  "authority",
  "account_authority",
  "provider_local_identity_unavailable",
  "provider_invalid_hint",
  "provider_route_expired",
  "provider_route_conflicted",
  "provider_invalid_provider_address",
  "provider_invalid_authority_address",
  "provider_invalid_authority_binding",
  "provider_ambiguous_authority_route",
  "provider_lifecycle_directory",
  "provider_lifecycle_health",
  "provider_local_device_mismatch",
  "provider_local_device_unauthorized",
  "provider_local_device_route_envelope_unavailable",
  "provider_clock_overflow",
  "provider_sequence_exhausted",
  "provider_sequence_conflict",
  "provider_device_route_envelope",
  "provider_room_device_route",
  "provider_sibling_provider_route",
  "provider_hint_store",
  "provider_room_account_authority",
  "provider_authority",
  "provider_account_authority",
  "provider_crypto",
  "provider_store",
]);
const roomLiveDiagnosticKeys = new Set([
  ...roomLiveDiagnosticCountKeys,
  "prewarmReady",
  "prewarmDirectoryFailure",
]);
const headReannouncementOutcomes = new Set([
  "prepare_unavailable",
  "manager_unavailable",
  "no_selected_session",
  "send_failed",
  "sent",
]);
const maxHeadReannouncementSourceEvents = 128;
const maxRetainedHeadReannouncementOutcomes = 16;

const accountSyncTriggers = new Set([
  "startup",
  "account_mutation",
  "interval",
  "route_upsert",
  "recovery_coalesced",
]);

const accountSyncFailureCounters = [
  "localStateFailures",
  "routeUnavailableFailures",
  "peerAuthorityFailures",
  "catalogFailures",
  "peerGovernanceFailures",
  "deviceSyncFailures",
  "manifestRefreshFailures",
  "runtimeTaskFailures",
  "attemptTimeoutFailures",
];

const accountSyncRouteCounts = [
  "deliveryRoutes",
  "roomJoinBootstrapRoutes",
  "directOnlyPeers",
  "unresolvedDeliveryPeers",
  "manifestRefreshRoutes",
  "unresolvedManifestDevices",
  "accountSyncRoutes",
  "unresolvedAccountSyncDevices",
  "joinedSpacePeerRoutes",
  "staticContactRouteCandidates",
  "staticSameAccountDeviceRouteCandidates",
];

function sanitizeRoomLiveDiagnostic(value) {
  if (!isPlainRecord(value)) return null;
  const keys = Object.keys(value);
  if (keys.length !== roomLiveDiagnosticKeys.size) return null;
  if (keys.some((key) => !roomLiveDiagnosticKeys.has(key))) return null;
  if (typeof value.prewarmReady !== "boolean") return null;
  if (
    value.prewarmDirectoryFailure !== null &&
    !roomLiveDirectoryFailures.has(value.prewarmDirectoryFailure)
  ) {
    return null;
  }
  const sanitized = {
    prewarmReady: value.prewarmReady,
    prewarmDirectoryFailure: value.prewarmDirectoryFailure,
  };
  for (const key of roomLiveDiagnosticCountKeys) {
    const count = safeCount(value[key], 0xffff_ffff);
    if (count === null) return null;
    sanitized[key] = count;
  }
  return sanitized;
}

function sanitizeHeadReannouncementOutcomes(value) {
  if (!isPlainRecord(value) || !Array.isArray(value.events)) return [];
  if (value.events.length > maxHeadReannouncementSourceEvents) return [];
  const outcomes = [];
  for (const event of value.events) {
    if (!isPlainRecord(event) || event.selectionTrigger !== "head_reannouncement") continue;
    if (!headReannouncementOutcomes.has(event.candidateDisposition)) return [];
    const attempted = safeCount(event.candidateCount, 4);
    if (attempted === null) return [];
    outcomes.push({ outcome: event.candidateDisposition, attempted });
  }
  return outcomes.slice(-maxRetainedHeadReannouncementOutcomes);
}

assert.deepEqual(
  sanitizeHeadReannouncementOutcomes({
    events: [
      {
        selectionTrigger: "head_reannouncement",
        candidateDisposition: "prepare_unavailable",
        candidateCount: 0,
      },
      {
        selectionTrigger: "head_reannouncement",
        candidateDisposition: "manager_unavailable",
        candidateCount: 0,
      },
      {
        selectionTrigger: "head_reannouncement",
        candidateDisposition: "no_selected_session",
        candidateCount: 0,
      },
      {
        selectionTrigger: "head_reannouncement",
        candidateDisposition: "send_failed",
        candidateCount: 2,
      },
      {
        selectionTrigger: "head_reannouncement",
        candidateDisposition: "sent",
        candidateCount: 2,
      },
    ],
  }),
  [
    { outcome: "prepare_unavailable", attempted: 0 },
    { outcome: "manager_unavailable", attempted: 0 },
    { outcome: "no_selected_session", attempted: 0 },
    { outcome: "send_failed", attempted: 2 },
    { outcome: "sent", attempted: 2 },
  ],
  "head reannouncement sanitizer changed",
);
assert.deepEqual(
  sanitizeHeadReannouncementOutcomes({
    events: [{
      selectionTrigger: "head_reannouncement",
      candidateDisposition: "unknown",
      candidateCount: 0,
    }],
  }),
  [],
  "unknown head reannouncement outcome was retained",
);
assert.deepEqual(
  sanitizeHeadReannouncementOutcomes({
    events: [{
      selectionTrigger: "head_reannouncement",
      candidateDisposition: "sent",
      candidateCount: 5,
    }],
  }),
  [],
  "over-fanout head reannouncement outcome was retained",
);
const headOutcomeFixture = {
  selectionTrigger: "head_reannouncement",
  candidateDisposition: "sent",
  candidateCount: 1,
};
assert.deepEqual(
  sanitizeHeadReannouncementOutcomes({
    events: Array.from({ length: maxHeadReannouncementSourceEvents + 1 }, () => headOutcomeFixture),
  }),
  [],
  "oversized head reannouncement trace was retained",
);
assert.equal(
  sanitizeHeadReannouncementOutcomes({
    events: Array.from({ length: maxRetainedHeadReannouncementOutcomes + 1 }, () => headOutcomeFixture),
  }).length,
  maxRetainedHeadReannouncementOutcomes,
  "head reannouncement retention bound changed",
);

function accountSyncDiagnosticValue(result) {
  if (!result.ok) return { state: "query_failed", code: errorCode(result.error) };
  if (result.value === null || result.value === undefined) return { state: "not_observed" };
  const summary = sanitizeAccountSyncDiagnostic(result.value);
  return summary === null ? { state: "invalid_shape" } : { state: "observed", ...summary };
}

function sanitizeAccountSyncDiagnostic(value) {
  if (!isPlainRecord(value) || !isPlainRecord(value.report)) return null;
  if (!accountSyncTriggers.has(value.trigger)) return null;
  const report = value.report;
  const summary = {
    trigger: value.trigger,
    routesConsidered: safeCount(report.routesConsidered, 0xffff_ffff),
    succeeded: safeCount(report.succeeded, 0xffff_ffff),
    deferred: safeCount(report.deferred, 0xffff_ffff),
    failed: safeCount(report.failed, 0xffff_ffff),
  };
  if (Object.values(summary).some((entry) => entry === null)) return null;
  const failureClasses = {};
  for (const field of accountSyncFailureCounters) {
    const count = safeCount(report[field], 0xffff_ffff);
    if (count === null) return null;
    failureClasses[field] = count;
  }
  summary.failureClasses = failureClasses;
  for (const field of ["lastCatalogFailure", "lastDeviceSyncFailure"]) {
    const code = stableDiagnosticCode(report[field]);
    if (code === undefined) return null;
    if (code !== null) summary[field] = code;
  }
  if (value.routes === null || value.routes === undefined) return summary;
  if (!isPlainRecord(value.routes)) return null;
  const routes = {};
  for (const field of accountSyncRouteCounts) {
    const count = safeCount(value.routes[field], 0xffff);
    if (count === null) return null;
    routes[field] = count;
  }
  summary.routes = routes;
  return summary;
}

function sanitizeSyncDiagnostics(value) {
  if (!Array.isArray(value)) return [];
  return value.slice(-8).flatMap((entry) => {
    if (!isPlainRecord(entry)) return [];
    const semantic = {};
    if (typeof entry.direction === "string") semantic.direction = entry.direction;
    if (typeof entry.outcome === "string") {
      semantic.outcome = entry.outcome;
      if (entry.outcome === "retry_scheduled") semantic.retryReason = entry.outcome;
    }
    if (
      Number.isSafeInteger(entry.failureCode) &&
      entry.failureCode >= 0 &&
      entry.failureCode <= 65_535
    ) {
      semantic.failureCode = entry.failureCode;
    }
    return Object.keys(semantic).length === 0 ? [] : [semantic];
  });
}

assert.ok(accountSyncTriggers.size > 0, "account sync sanitizer triggers initialize before workflow");
assert.ok(
  accountSyncFailureCounters.length > 0 && accountSyncRouteCounts.length > 0,
  "account sync sanitizer fields initialize before workflow",
);

assert.equal(path.dirname(artifacts), targetRoot, "evidence path escaped repository target");
await access(desktopExecutable);
await rm(artifacts, { recursive: true, force: true });
await mkdir(artifacts, { recursive: true });
await mkdir(path.dirname(evidenceFile), { recursive: true });
const execution = await executionEvidence();

const linuxVaultBaseline = await captureLinuxVaultBaseline();
const runtimeOwner = await createRuntimeRoot("hub-spaces-runtime-");
const clients = await prepareRuntimeClients(runtimeOwner, clientIds);
const clientById = new Map(clients.map((client) => [client.clientId, client]));
const apps = new Map();
const accounts = new Map();
const secrets = new SecretRegistry();
const evidence = { clients: [], steps: [], complete: false, execution };
const failureDiagnostics = new Map();
const roomDetailCorrelation = createRoomDetailCorrelationTrace();
let primaryFailure = null;
let activeSpaceId = null;
let workflowPhase = "setup";
let metadataEvidenceCapture = null;
let metadataDObservation = null;
const firstMessageBindings = firstMessageCorrelationEnabled
  ? createFirstMessageBindings({
      registerSecret: (value, ephemeral) => secrets.add(value, ephemeral),
    })
  : null;
let firstMessageCapture = null;
let firstMessageCaptureFailure = null;

try {
  for (const app of await launchDesktopClients({
    clients,
    executable: desktopExecutable,
    chromium,
    startupTimeoutMs,
  })) {
    apps.set(app.client.clientId, app);
  }
  const ownedPids = [...apps.values()].map((current) => current.appPid);
  assert.ok(ownedPids.every((pid) => Number.isInteger(pid) && pid > 0));
  assert.equal(new Set(ownedPids).size, ownedPids.length, "owned process ids are not unique");
  const created = await Promise.all([
    createReadyAccount(app("owner-a1"), "Owner A", secrets),
    createReadyAccount(app("member-b1"), "Member B", secrets),
    createReadyAccount(app("member-c1"), "Member C", secrets),
    createReadyAccount(app("invitee-d1"), "Invitee D", secrets),
  ]);
  for (const [clientId, account] of [
    ["owner-a1", created[0]],
    ["member-b1", created[1]],
    ["member-c1", created[2]],
    ["invitee-d1", created[3]],
  ]) {
    accounts.set(clientId, account);
  }
  await Promise.all(
    ["owner-a1", "member-b1", "member-c1", "invitee-d1"].map((clientId) =>
      waitForNetworkReady(app(clientId), clientId),
    ),
  );

  const paired = await pairOwnerDevice(
    app("owner-a1"),
    app("owner-a2"),
    account("owner-a1"),
    secrets,
  );
  accounts.set("owner-a2", paired);
  await waitForNetworkReady(app("owner-a2"), "owner-a2");
  step("setup", "pair", "ready");

  for (const targetId of ["member-b1", "member-c1", "invitee-d1"]) {
    await connectAccounts(app("owner-a1"), app(targetId), account("owner-a1"), account(targetId), secrets);
    await assertNetworkStable(app("owner-a1"), `owner-a1 after connecting ${targetId}`);
  }

  workflowPhase = "initial_room_install";
  const createdSpace = await invoke(app("owner-a1"), "create_space", {
    name: "Runtime Space",
    visibility: "unlisted",
    joinPolicy: "open",
  });
  assertMutationWrite(createdSpace, "inserted");
  const spaceId = createdSpace.spaceId;
  activeSpaceId = spaceId;
  const defaultChannel = await invoke(app("owner-a1"), "create_space_channel", {
    spaceId,
    name: "general",
    topic: "runtime",
    position: 0,
  });
  assertMutationWrite(defaultChannel, "inserted", createdSpace.roomRevision);
  const channelId = defaultChannel.channel.channelId;
  step("setup", "create", "passed");
  step("setup", "create_channel", "passed");

  await waitForSpaceReady(app("owner-a2"), spaceId, "paired owner device");
  await waitForConvergence(
    [app("owner-a1"), app("owner-a2")],
    spaceId,
    channelId,
    "paired owner initial convergence",
    [],
  );
  step("setup", "sync", "converged");

  workflowPhase = "initial_joined_convergence";
  for (const targetId of ["member-b1", "member-c1"]) {
    await joinSpace({
      owner: app("owner-a1"),
      target: app(targetId),
      ownerAccount: account("owner-a1"),
      targetAccount: account(targetId),
      spaceId,
    });
    step("online", "approve", "ready");
  }

  await waitForConvergence(memberApps(), spaceId, channelId, "initial joined convergence", []);
  step("online", "sync", "converged");

  workflowPhase = "second_channel_metadata";
  const beforeLiveChannel = await waitForReadableSpaceDetail(
    app("owner-a1"),
    spaceId,
    "Second channel",
  );
  const liveChannel = await invoke(app("owner-a1"), "create_space_channel", {
    spaceId,
    name: "field-notes",
    topic: "live-metadata",
    position: 1,
  });
  assertMutationWrite(liveChannel, "inserted", beforeLiveChannel.space.revision);
  const liveChannelId = liveChannel.channel.channelId;
  const liveMetadata = await waitForConvergence(
    memberApps(),
    spaceId,
    channelId,
    "live channel create convergence",
    [],
    [],
    {
      terminalQueryError: terminalStopEnabled({ metadataOnly, workflowPhase })
        ? isTypedCanonicalDetailBackendUnavailable
        : null,
      settledMetadata: {
        defaultChannelId: channelId,
        secondChannelId: liveChannelId,
        readDetailAttemptHighWater: () => roomDetailCorrelation.detailAttemptHighWater(),
      },
    },
  );
  metadataEvidenceCapture = await captureMetadataCorrelationFromSettledRound(
    spaceId,
    liveMetadata.settledRound,
  );
  metadataDObservation = await captureExpectedRoomAbsence(app("invitee-d1"), spaceId);
  evidence.metadataCorrelation = finalizeSettledMetadataEvidence({
    capture: metadataEvidenceCapture,
    finalDetailAttemptHighWater: roomDetailCorrelation.detailAttemptHighWater(),
    metadataOnly,
    dObservation: metadataDObservation,
  });
  assert.equal(
    metadataEvidenceCapture.diagnosticObservations.every(
      ({ diagnosticOutcome }) => diagnosticOutcome === "success",
    ),
    true,
    "settled metadata diagnostics are unavailable",
  );
  assert.equal(
    metadataDObservation.diagnosticOutcome,
    "success",
    "D expected-absence diagnostic is unavailable",
  );
  roomDetailCorrelation.markMetadataConverged();
  step("online", "create_channel", "converged");

  if (!metadataOnly) {
  let firstMessageBaseline = liveMetadata.representativeState;
  if (!firstMessageOnly) {
  workflowPhase = "rename_reorder";
  await updateSpaceChannel(app("owner-a1"), spaceId, channelId, {
    name: null,
    topic: { kind: "unchanged" },
    position: 1,
  });
  await updateSpaceChannel(app("owner-a1"), spaceId, liveChannelId, {
    name: "operations",
    topic: { kind: "unchanged" },
    position: 0,
  });
  firstMessageBaseline = await waitForConvergence(
    memberApps(),
    spaceId,
    channelId,
    "live channel rename and reorder convergence",
    [],
    [
      { channelId: liveChannelId, name: "operations", position: 0, archived: false },
      { channelId, name: "general", position: 1, archived: false },
    ],
  );
  assert.deepEqual(
    firstMessageBaseline.channels.map(({ channelId: id, name, position }) => ({ id, name, position })),
    [
      { id: liveChannelId, name: "operations", position: 0 },
      { id: channelId, name: "general", position: 1 },
    ],
    "accepted channel product order did not converge",
  );
  step("online", "update_channel", "converged");
  }

  workflowPhase = "first_message";
  assert.equal(firstMessageBaseline.messages.length, 0, "first-message barrier is not empty");
  if (firstMessageCorrelationEnabled) {
    const begun = await Promise.all(
      memberApps().map((current) =>
        invoke(current, "begin_space_first_message_correlation", { spaceId })
      ),
    );
    assert.equal(begun.every(({ status, runOrdinal }) =>
      status === "ready" && runOrdinal === "1"
    ), true, "first-message collector did not start exactly once");
  }
  const ownerMessage = await sendMessage(app("owner-a1"), spaceId, channelId, "live-owner");
  firstMessageBindings?.bind({
    alias: "M_OWNER",
    authorClient: "A1",
    authorAccountRole: "owner",
    authorDeviceRole: "primary",
    response: ownerMessage,
  });
  const pairedOwnerMessage = await sendMessage(
    app("owner-a2"),
    spaceId,
    channelId,
    "live-owner-paired",
  );
  firstMessageBindings?.bind({
    alias: "M_PAIRED",
    authorClient: "A2",
    authorAccountRole: "owner",
    authorDeviceRole: "paired",
    response: pairedOwnerMessage,
  });
  const memberMessage = await sendMessage(
    app("member-b1"),
    spaceId,
    channelId,
    "live-member-b",
  );
  const liveMessageIds = [ownerMessage.messageId, pairedOwnerMessage.messageId, memberMessage.messageId];
  firstMessageBindings?.bind({
    alias: "M_MEMBER_B",
    authorClient: "B",
    authorAccountRole: "member",
    authorDeviceRole: "primary",
    response: memberMessage,
  });
  if (firstMessageCorrelationEnabled) {
    const operationIds = firstMessageBindings.rawOperationIds();
    const bound = await Promise.all(
      memberApps().map((current) =>
        invoke(current, "bind_space_first_message_operations", { spaceId, operationIds })
      ),
    );
    assert.equal(
      bound.every(({ status, runOrdinal }) => status === "bound" && runOrdinal === "1"),
      true,
      "first-message operations were not bound on every participant",
    );
  }
  let firstMessageConvergenceError = null;
  try {
    await waitForConvergence(
      memberApps(),
      spaceId,
      channelId,
      "live message convergence",
      liveMessageIds,
    );
  } catch (error) {
    firstMessageConvergenceError = error;
  }
  if (firstMessageCorrelationEnabled) {
    try {
      firstMessageCapture = await captureFirstMessageCorrelation(
        spaceId,
        channelId,
        firstMessageBindings,
      );
    } catch (error) {
      firstMessageCaptureFailure = {
        failureCode: error.firstMessageFailureCode ?? "capture_unavailable",
        sealedCaptures: error.sealedCaptures ?? {},
      };
      throw error;
    }
  }
  if (firstMessageConvergenceError !== null) throw firstMessageConvergenceError;
  step("online", "send_message", "converged");

  if (!firstMessageOnly) {
  workflowPhase = "offline_restart";
  await stopClient("member-c1");
  const beforeOfflineMutation = await waitForReadableSpaceDetail(
    app("owner-a1"),
    spaceId,
    "offline mutation",
  );
  const archivedLiveChannel = await invoke(app("owner-a1"), "archive_space_channel", {
    spaceId,
    channelId: liveChannelId,
    expectedRoomRevision: beforeOfflineMutation.space.revision,
  });
  assertMutationWrite(archivedLiveChannel, "inserted", beforeOfflineMutation.space.revision);
  const offlineChannelUpdate = await invoke(app("owner-a1"), "update_space_channel", {
    spaceId,
    channelId,
    expectedRoomRevision: archivedLiveChannel.roomRevision,
    name: null,
    topic: { kind: "set", value: "offline-catch-up" },
    position: 0,
  });
  assertMutationWrite(offlineChannelUpdate, "inserted", archivedLiveChannel.roomRevision);
  const offlineMessage = await sendMessage(
    app("owner-a1"),
    spaceId,
    channelId,
    "offline-member-c",
  );
  const retainedMessageIds = [...liveMessageIds, offlineMessage.messageId];
  step("offline", "update_channel", "passed");
  step("offline", "archive_channel", "passed");
  step("offline", "send_message", "passed");

  await relaunchClient("member-c1");
  await assertReadyIdentity("member-c1");
  await waitForNetworkReady(app("member-c1"), "member-c1 reconnect");
  await waitForSpaceReady(app("member-c1"), spaceId, "member-c1 reconnect");
  const caughtUp = await waitForConvergence(
    memberApps(),
    spaceId,
    channelId,
    "offline catch-up convergence",
    retainedMessageIds,
  );
  assert.equal(
    caughtUp.channels.some((channel) => channel.channelId === liveChannelId),
    false,
    "offline client retained archived channel",
  );
  step("reconnect", "sync", "converged");

  await stopClients([...apps.keys()]);
  for (const clientId of clientIds) await relaunchClient(clientId);
  await Promise.all(clientIds.map(assertReadyIdentity));
  await Promise.all(clientIds.map((clientId) => waitForNetworkReady(app(clientId), `${clientId} restart`)));
  await Promise.all(
    ["owner-a1", "owner-a2", "member-b1", "member-c1"].map((clientId) =>
      waitForSpaceReady(app(clientId), spaceId, `${clientId} restart`),
    ),
  );
  await waitForConvergence(memberApps(), spaceId, channelId, "all-client restart convergence", retainedMessageIds);
  step("restart", "restart", "converged");

  await assertAllowedAction(
    app("owner-a1"),
    spaceId,
    channelId,
    ownerMessage.messageId,
    "edit",
  );
  await applyAction(app("owner-a1"), spaceId, channelId, ownerMessage.messageId, {
    kind: "edit",
    text: "live-owner-edited",
    mentionedAccountIds: [],
  });
  const editedState = await waitForConvergence(
    memberApps(),
    spaceId,
    channelId,
    "edit convergence",
    retainedMessageIds,
  );
  const editedMessage = findMessage(editedState, ownerMessage.messageId);
  assert.equal(editedMessage.text, "live-owner-edited", "edited text did not converge");
  assert.equal(editedMessage.edited, true, "edit marker did not converge");
  assert.equal(editedMessage.deleted, false, "edit unexpectedly deleted message");
  step("online", "edit_message", "converged");

  await assertAllowedAction(
    app("member-b1"),
    spaceId,
    channelId,
    ownerMessage.messageId,
    "add_reaction",
  );
  await applyAction(app("member-b1"), spaceId, channelId, ownerMessage.messageId, {
    kind: "add_reaction",
    reaction: "+1",
  });
  const reactedState = await waitForConvergence(
    memberApps(),
    spaceId,
    channelId,
    "reaction convergence",
    retainedMessageIds,
  );
  assert.deepEqual(
    findMessage(reactedState, ownerMessage.messageId).reactions,
    [{ accountId: account("member-b1").accountId, reaction: "+1" }],
    "reaction actor/value did not converge",
  );
  step("online", "react", "converged");

  await assertAllowedAction(
    app("owner-a1"),
    spaceId,
    channelId,
    ownerMessage.messageId,
    "pin",
  );
  await applyAction(app("owner-a1"), spaceId, channelId, ownerMessage.messageId, { kind: "pin" });
  const pinnedState = await waitForConvergence(
    memberApps(),
    spaceId,
    channelId,
    "pin convergence",
    retainedMessageIds,
  );
  assert.equal(
    findMessage(pinnedState, ownerMessage.messageId).pinned,
    true,
    "pin state did not converge",
  );
  step("online", "pin", "converged");

  const deletedMessage = await sendMessage(
    app("owner-a1"),
    spaceId,
    channelId,
    "delete-candidate",
  );
  const allMessageIds = [...retainedMessageIds, deletedMessage.messageId];
  await waitForConvergence(memberApps(), spaceId, channelId, "delete candidate convergence", allMessageIds);
  await assertAllowedAction(
    app("owner-a1"),
    spaceId,
    channelId,
    deletedMessage.messageId,
    "delete",
  );
  await applyAction(app("owner-a1"), spaceId, channelId, deletedMessage.messageId, {
    kind: "delete",
  });
  const deletedState = await waitForConvergence(
    memberApps(),
    spaceId,
    channelId,
    "delete convergence",
    allMessageIds,
  );
  const tombstone = findMessage(deletedState, deletedMessage.messageId);
  assert.equal(tombstone.deleted, true, "delete tombstone did not converge");
  assert.equal(tombstone.text, null, "delete tombstone retained message text");
  assert.deepEqual(tombstone.mentionedAccountIds, [], "delete tombstone retained mentions");
  assert.deepEqual(tombstone.reactions, [], "delete tombstone retained reactions");
  step("online", "delete_message", "converged");

  workflowPhase = "invite_revoke";
  const dInvite = await inviteMember(
    app("owner-a1"),
    app("invitee-d1"),
    account("owner-a1"),
    account("invitee-d1"),
    spaceId,
  );
  const { response: revokedInvite, roomRevision: beforeRevokeRevision } =
    await invokeFreshRoomMutation(
      app("owner-a1"),
      spaceId,
      "Space invite revoke",
      "revoke_space_invite",
      { targetAccountId: account("invitee-d1").accountId },
    );
  assertGovernanceMutation(
    revokedInvite,
    "revoke_invite",
    "inserted",
    beforeRevokeRevision,
  );
  await waitForOutgoingInvite(
    app("owner-a1"),
    spaceId,
    account("invitee-d1").accountId,
    "revoked",
  );
  const staleAcceptance = await captureInvoke(app("invitee-d1"), "accept_space_invite", {
    spaceId,
    inviteOperationId: dInvite.inviteOperationId,
  });
  if (staleAcceptance.ok) {
    assert.ok(
      ["inserted", "already_accepted"].includes(staleAcceptance.value.write),
      "stale invite acceptance returned unexpected write",
    );
    let lastJoinDeliveryState = null;
    try {
      await poll("revoked invite join request did not settle", async () => {
        const incoming = await findIncomingInvite(
          app("invitee-d1"),
          spaceId,
          account("owner-a1").accountId,
        );
        lastJoinDeliveryState = incoming?.joinDeliveryState ?? null;
        return ["received", "retired"].includes(lastJoinDeliveryState) ? incoming : null;
      });
    } catch (error) {
      const network = await captureInvoke(app("invitee-d1"), "get_space_network_diagnostic", {
        spaceId,
      });
      throw new Error(
        `revoked invite join request did not settle; state=${lastJoinDeliveryState}; delivery=${JSON.stringify(diagnosticValue(network)?.delivery ?? null)}; ${String(error)}`,
      );
    }
    const authority = await waitForReadableSpaceDetail(
      app("owner-a1"),
      spaceId,
      "Revoked invite authority check",
    );
    await expectCommandErrorOneOf(app("owner-a1"), "approve_space_join_request", {
      spaceId,
      requesterAccountId: account("invitee-d1").accountId,
      requestNonce: staleAcceptance.value.requestNonce,
      expectedRoomRevision: authority.space.revision,
    }, ["space_invite_inactive", "space_join_request_not_found"]);
  } else {
    assert.equal(
      errorCode(staleAcceptance.error),
      "space_invite_inactive",
      "revoked invite failed with wrong authority code",
    );
  }
  await poll("revoked invitee appeared in owner membership roster", async () => {
    const roster = await invoke(app("owner-a1"), "get_space_members", {
      spaceId,
      cursor: null,
      limit: 100,
    });
    return roster.members.every(
      (member) => member.accountId !== account("invitee-d1").accountId,
    )
      ? roster
      : null;
  });
  await waitForSpaceAccessDenied(app("invitee-d1"), spaceId, "revoked invitee");
  await expectCommandErrorOneOf(app("invitee-d1"), "send_space_message", {
    spaceId,
    channelId,
    text: "revoked-invite-denial-probe",
    mentionedAccountIds: [],
    attachmentSelectionToken: null,
  }, ["space_access_denied", "space_not_found"]);
  step("online", "revoke_invite", "passed");

  workflowPhase = "governance";
  await changeGovernance(app("owner-a1"), spaceId, {
    kind: "remove",
    targetAccountId: account("member-b1").accountId,
  });
  await waitForSpaceAccessDenied(app("member-b1"), spaceId, "removed member");
  await expectCommandErrorOneOf(app("member-b1"), "send_space_message", {
    spaceId,
    channelId,
    text: "removed-denial-probe",
    mentionedAccountIds: [],
    attachmentSelectionToken: null,
  }, ["space_access_denied", "space_not_found"]);
  await waitForConvergence(
    [app("owner-a1"), app("owner-a2"), app("member-c1")],
    spaceId,
    channelId,
    "post-removal convergence",
    allMessageIds,
  );
  step("online", "remove_member", "denied");

  await changeGovernance(app("owner-a1"), spaceId, {
    kind: "ban",
    targetAccountId: account("member-c1").accountId,
  });
  await waitForSpaceAccessDenied(app("member-c1"), spaceId, "banned member");
  await expectCommandErrorOneOf(app("member-c1"), "send_space_message", {
    spaceId,
    channelId,
    text: "banned-denial-probe",
    mentionedAccountIds: [],
    attachmentSelectionToken: null,
  }, ["space_access_denied", "space_not_found"]);
  await waitForConvergence(
    [app("owner-a1"), app("owner-a2")],
    spaceId,
    channelId,
    "paired-owner terminal convergence",
    allMessageIds,
  );
  step("online", "ban_member", "denied");
  }
  }

  workflowPhase = "final_convergence";
  await assertNoPageErrors();
  await assertEphemeralSecretsAbsentFromPages();
  if (!metadataOnly && !firstMessageOnly) {
    await canonicalState(app("owner-a1"), spaceId, channelId);
  }
  step("teardown", "sync", "passed");
} catch (error) {
  primaryFailure = error;
  workflowPhase = "failure_diagnostic_capture";
  if (
    metadataOnly
    && error instanceof MetadataTerminalQueryError
    && activeSpaceId !== null
  ) {
    try {
      const capture = await captureTerminalCorrelationSummaries(
        [...apps.values()],
        activeSpaceId,
      );
      roomDetailCorrelation.recordSummaryCapture(capture.outcome);
    } catch (correlationError) {
      roomDetailCorrelation.recordSummaryCapture("unavailable");
      primaryFailure = new AggregateError(
        [error, correlationError],
        "metadata terminal and summary-only correlation failed",
      );
    }
  }
  await Promise.allSettled(
    [...apps.values()].map((current) =>
      recordFailureDiagnostic(current, activeSpaceId, "workflow", "workflow_failed"),
    ),
  );
  if (metadataOnly && activeSpaceId !== null) {
    const expectedAbsent = failureDiagnostics.get("invitee-d1");
    if (expectedAbsent?.authorityState === "missing_room") {
      roomDetailCorrelation.markExpectedAbsence("D");
    }
  }
  step("teardown", "sync", "failed");
}

evidence.clients = clients.map((client) => ({
  clientId: client.clientId,
  launches: client.launches,
}));

const finalizationFailures = [];
try {
  await stopClients([...apps.keys()]);
} catch (error) {
  finalizationFailures.push(error);
}
if (finalizationFailures.length === 0) {
  try {
    await assertEphemeralSecretsAbsentFromRuntime();
  } catch (error) {
    finalizationFailures.push(error);
  }
}
try {
  await restoreLinuxVaultBaseline(
    linuxVaultBaseline,
    clients.map((client) => client.dataDir),
  );
} catch (error) {
  finalizationFailures.push(error);
}
try {
  await removeRuntimeRoot(runtimeOwner);
} catch (error) {
  finalizationFailures.push(error);
}
evidence.execution.processLeak = apps.size !== 0;
evidence.execution.teardownStatus = finalizationFailures.length === 0 ? "complete" : "failed";
evidence.complete = primaryFailure === null && finalizationFailures.length === 0;
if (metadataEvidenceCapture !== null && metadataDObservation !== null) {
  evidence.metadataCorrelation = finalizeSettledMetadataEvidence({
    capture: metadataEvidenceCapture,
    finalDetailAttemptHighWater: roomDetailCorrelation.detailAttemptHighWater(),
    metadataOnly,
    dObservation: metadataDObservation,
  });
}
if (firstMessageCapture !== null && firstMessageBindings !== null) {
  try {
    evidence.firstMessageCorrelation = buildFirstMessageCorrelationEvidence({
      bindings: firstMessageBindings,
      ...firstMessageCapture,
      metadataControlState:
        metadataEvidenceCapture !== null
        && metadataDObservation?.diagnosticOutcome === "success"
        && metadataDObservation.authorityState === "missing_room"
          ? "green"
          : "unavailable",
      dExpectedAbsence:
        metadataDObservation?.diagnosticOutcome === "success"
        && metadataDObservation.authorityState === "missing_room",
      manualRetry: evidence.execution.manualRetryCount,
      teardownComplete: evidence.execution.teardownStatus === "complete",
      processLeak: evidence.execution.processLeak,
    });
  } catch (error) {
    finalizationFailures.push(error);
  }
} else if (firstMessageCaptureFailure !== null && firstMessageBindings !== null) {
  try {
    evidence.firstMessageCorrelation = buildUnavailableFirstMessageCorrelationEvidence({
      bindings: firstMessageBindings,
      ...firstMessageCaptureFailure,
      metadataControlState:
        metadataEvidenceCapture !== null
        && metadataDObservation?.diagnosticOutcome === "success"
        && metadataDObservation.authorityState === "missing_room"
          ? "green"
          : "unavailable",
      dExpectedAbsence:
        metadataDObservation?.diagnosticOutcome === "success"
        && metadataDObservation.authorityState === "missing_room",
      manualRetry: evidence.execution.manualRetryCount,
      teardownComplete: evidence.execution.teardownStatus === "complete",
      processLeak: evidence.execution.processLeak,
    });
  } catch (error) {
    finalizationFailures.push(error);
  }
}
evidence.complete = primaryFailure === null && finalizationFailures.length === 0;
evidence.roomDetailCorrelation = roomDetailCorrelation.snapshot();
if (failureDiagnostics.size > 0) {
  evidence.failureDiagnostics = [...failureDiagnostics.values()];
}
try {
  await writeSanitizedEvidence(evidenceFile, evidence, {
    secretValues: secrets.values(),
  });
} catch (error) {
  finalizationFailures.push(error);
}
secrets.clear();
firstMessageBindings?.clear();

if (primaryFailure !== null || finalizationFailures.length > 0) {
  throw new AggregateError(
    [primaryFailure, ...finalizationFailures].filter((error) => error !== null),
    "Spaces runtime acceptance failed",
  );
}
process.stdout.write(`Spaces runtime acceptance passed; evidence: ${evidenceFile}\n`);

function app(clientId) {
  const current = apps.get(clientId);
  assert.ok(current, `client ${clientId} is not running`);
  return current;
}

function account(clientId) {
  const current = accounts.get(clientId);
  assert.ok(current, `client ${clientId} has no recorded account`);
  return current;
}

async function captureFirstMessageCorrelation(spaceId, channelId, bindings) {
  const operationIds = bindings.rawOperationIds();
  const messageIds = bindings.rawMessageIds();
  const byLabel = new Map([
    ["A1", app("owner-a1")],
    ["A2", app("owner-a2")],
    ["B", app("member-b1")],
    ["C", app("member-c1")],
  ]);
  const capture = async (seal) => {
    const results = await Promise.allSettled([...byLabel].map(async ([label, current]) => [
      label,
      await invoke(current, "capture_space_first_message_correlation", {
        spaceId,
        channelId,
        operationIds,
        seal,
      }),
    ]));
    const values = {};
    const failures = [];
    for (const result of results) {
      if (result.status === "fulfilled") values[result.value[0]] = result.value[1];
      else failures.push(result.reason);
    }
    return { values, failures };
  };
  let capturesBefore = {};
  let queryPresenceByClient = {};
  let captureFailure = null;
  let failureCode = "capture_unavailable";
  let sealedCaptures = {};
  try {
    const before = await capture(false);
    capturesBefore = before.values;
    if (before.failures.length > 0) throw new AggregateError(before.failures, "initial capture failed");
    if (Object.values(capturesBefore).some(({ durable }) => durable.status !== "available")) {
      throw new Error("initial durable capture unavailable");
    }
    queryPresenceByClient = await settleFirstMessageQueryPresence({
      clientLabels: [...byLabel.keys()],
      messageIds,
      queryState: async (label) => canonicalState(byLabel.get(label), spaceId, channelId),
      settle: async (operation) =>
        pollUntil(operation, {
          message: "first-message canonical query did not settle",
          timeoutMs: invokeTimeoutMs,
          intervalMs: 500,
          shouldRetryError: isRetryableFirstMessageQueryError,
        }),
    });
  } catch (error) {
    captureFailure = error;
    failureCode = Object.keys(capturesBefore).length === 4
      ? "query_unavailable"
      : "capture_unavailable";
  } finally {
    const sealed = await capture(true);
    sealedCaptures = sealed.values;
    if (sealed.failures.length > 0) {
      const sealFailure = new AggregateError(sealed.failures, "final correlation seal failed");
      captureFailure = captureFailure === null
        ? sealFailure
        : new AggregateError([captureFailure, sealFailure], "capture and seal failed");
      failureCode = "seal_unavailable";
    } else if (Object.values(sealedCaptures).some(({ durable }) =>
      durable.status !== "available"
    )) {
      captureFailure = captureFailure ?? new Error("final durable capture unavailable");
      failureCode = "capture_unavailable";
    }
  }
  if (captureFailure !== null) {
    const error = new Error(`first-message correlation ${failureCode}`);
    error.firstMessageFailureCode = failureCode;
    error.sealedCaptures = sealedCaptures;
    error.cause = captureFailure;
    throw error;
  }
  return { capturesBefore, capturesAfter: sealedCaptures, queryPresenceByClient };
}

function memberApps() {
  return [app("owner-a1"), app("owner-a2"), app("member-b1"), app("member-c1")];
}

async function executionEvidence() {
  const source = spawnSync("git", ["rev-parse", "HEAD"], {
    cwd: repoRoot,
    encoding: "utf8",
    windowsHide: true,
  });
  assert.equal(source.status, 0, "source SHA query failed");
  const worktree = spawnSync("git", ["status", "--porcelain"], {
    cwd: repoRoot,
    encoding: "utf8",
    windowsHide: true,
  });
  assert.equal(worktree.status, 0, "worktree state query failed");
  const profile = path.basename(path.dirname(desktopExecutable));
  assert.match(profile, /^(?:debug|release)$/u, "desktop executable profile is unsupported");
  return {
    sourceSha: source.stdout.trim().toLowerCase(),
    binarySha256: await sha256File(desktopExecutable),
    harnessSha256: await sha256File(fileURLToPath(import.meta.url)),
    runtimeHarnessSha256: await sha256File(
      fileURLToPath(new URL("./runtime/harness.mjs", import.meta.url)),
    ),
    roomDetailCorrelationSha256: await sha256File(
      fileURLToPath(new URL("./runtime/room-detail-correlation.mjs", import.meta.url)),
    ),
    terminalStopSha256: await sha256File(
      fileURLToPath(new URL("./runtime/metadata-terminal-stop.mjs", import.meta.url)),
    ),
    canonicalBackendErrorSha256: await sha256File(
      fileURLToPath(new URL("./runtime/canonical-backend-error.mjs", import.meta.url)),
    ),
    settledMetadataEvidenceSha256: await sha256File(
      fileURLToPath(new URL("./runtime/settled-metadata-evidence.mjs", import.meta.url)),
    ),
    firstMessageCorrelationSha256: await sha256File(
      fileURLToPath(new URL("./runtime/first-message-correlation.mjs", import.meta.url)),
    ),
    firstMessageRustCorrelationSha256: await sha256File(
      path.join(repoRoot, "crates", "hub-app", "src", "first_message_correlation.rs"),
    ),
    platform: process.platform,
    profile,
    worktreeState: worktree.stdout.trim() === "" ? "clean" : "dirty",
    manualRetryCount: 0,
    isolatedClients: true,
    teardownStatus: "failed",
    processLeak: true,
  };
}

async function sha256File(file) {
  return createHash("sha256").update(await readFile(file)).digest("hex");
}

async function captureMetadataCorrelationFromSettledRound(spaceId, settledRound) {
  const clientIdsByLabel = new Map([
    ["A1", "owner-a1"],
    ["A2", "owner-a2"],
    ["B", "member-b1"],
    ["C", "member-c1"],
  ]);
  return captureSettledMetadataEvidence({
    settledRound,
    readDetailAttemptHighWater: () => roomDetailCorrelation.detailAttemptHighWater(),
    captureDiagnostic: async (clientLabel) => {
      const clientId = clientIdsByLabel.get(clientLabel);
      assert.notEqual(clientId, undefined, "metadata diagnostic client is unknown");
      const result = await captureInvoke(
        app(clientId),
        "get_space_network_diagnostic",
        { spaceId },
      );
      if (!result.ok) return unavailableDiagnosticObservation(clientLabel, "command_unavailable");
      try {
        assert.ok(result.value.metadataSession, `${clientId} metadata correlation is absent`);
        const trace = sanitizeMetadataCorrelationTrace(result.value.metadataSession, clientLabel);
        roomDetailCorrelation.observePrivateSummary(clientLabel, result.value.spaceProjection);
        return successfulDiagnosticObservation({ clientLabel, trace });
      } catch {
        return unavailableDiagnosticObservation(clientLabel, "invalid_response");
      }
    },
  });
}

async function captureExpectedRoomAbsence(current, spaceId) {
  const result = await captureInvoke(current, "get_space_network_diagnostic", { spaceId });
  if (!result.ok) return unavailableDObservation("command_unavailable");
  try {
    assert.equal(
      result.value.targetAuthorityState,
      "missing_room",
      "D unexpectedly gained room authority",
    );
    roomDetailCorrelation.observePrivateSummary("D", result.value.spaceProjection);
    roomDetailCorrelation.markExpectedAbsence("D");
    return successfulDObservation();
  } catch {
    return unavailableDObservation("invalid_response");
  }
}

async function captureTerminalCorrelationSummaries(participants, spaceId) {
  return captureSummaryOnly(
    participants,
    async (current) => {
      const diagnostic = await invoke(current, "get_space_network_diagnostic", { spaceId });
      const clientLabel = roomDetailClientLabel(current);
      if (clientLabel === "D") {
        assert.equal(
          diagnostic.targetAuthorityState,
          "missing_room",
          "D unexpectedly gained room authority",
        );
      }
      return diagnostic;
    },
    (current, diagnostic) => {
      const clientLabel = roomDetailClientLabel(current);
      roomDetailCorrelation.observePrivateSummary(clientLabel, diagnostic.spaceProjection);
      if (clientLabel === "D") roomDetailCorrelation.markExpectedAbsence("D");
    },
  );
}

async function createReadyAccount(current, displayName, registry) {
  const response = await invoke(current, "create_account");
  const phrase = response.backupWords;
  assert.match(phrase, /^\S+(?:\s+\S+){11,}$/u, "account backup phrase is invalid");
  registry.add(phrase, true);
  const words = phrase.trim().split(/\s+/u);
  const verificationWords = response.verificationPositions.map((position) => {
    assert.ok(Number.isInteger(position) && position >= 0 && position < words.length);
    return words[position];
  });
  response.backupWords = "";
  const confirmed = await invoke(current, "confirm_account_backup", { verificationWords });
  verificationWords.fill("");
  words.fill("");
  assert.equal(confirmed.account.state, "ready");
  await invoke(current, "update_profile", { displayName, about: "", status: "" });
  return waitForReadyIdentity(current, confirmed.account.accountId, displayName);
}

async function pairOwnerDevice(owner, joiner, ownerAccount, registry) {
  const started = await invoke(joiner, "start_device_pairing");
  assert.equal(started.account.state, "uninitialized");
  assert.equal(started.account.pairing?.state, "waiting");
  let pairingCode = started.account.pairing.pairing_code;
  registry.add(pairingCode, true);
  await invoke(owner, "approve_pairing", { pairingCode });
  started.account.pairing.pairing_code = "";
  pairingCode = "";
  const paired = await poll("paired owner device did not become ready", async () => {
    const current = await snapshot(joiner);
    return current.account.state === "ready" ? current.account : null;
  });
  assert.equal(paired.accountId, ownerAccount.accountId, "paired device changed account identity");
  assert.notEqual(paired.deviceId, ownerAccount.deviceId, "paired device reused device identity");
  return paired;
}

async function connectAccounts(owner, target, ownerAccount, targetAccount, registry) {
  const prepared = await invoke(target, "prepare_friend_invite");
  assert.equal(prepared.account.state, "ready");
  let friendInvite = prepared.account.friendInvite;
  assert.equal(typeof friendInvite, "string");
  registry.add(friendInvite, true);
  const requested = await invoke(owner, "request_friend", {
    friendInvite,
    displayName: ownerAccount.profile?.displayName ?? "Owner A",
  });
  await assertFriendNetworkRefresh(owner, requested, `request ${targetAccount.accountId}`);
  prepared.account.friendInvite = null;
  friendInvite = "";
  await poll("target did not receive friend request", async () => {
    const current = await snapshot(target);
    if (current.account.state !== "ready") return null;
    const contact = current.account.contacts.find(
      (item) => item.accountId === ownerAccount.accountId && item.requestId === requested.requestId,
    );
    return contact?.state === "pending" ? contact : null;
  });
  const accepted = await invoke(target, "accept_contact", { requestId: requested.requestId });
  await assertFriendNetworkRefresh(target, accepted, `accept ${ownerAccount.accountId}`);
  await Promise.all([
    waitForContact(owner, targetAccount.accountId, "accepted"),
    waitForContact(target, ownerAccount.accountId, "accepted"),
  ]);
}

async function assertFriendNetworkRefresh(current, response, label) {
  if (!response.networkRefreshFailed) return;
  const diagnostic = await captureInvoke(current, "get_space_network_diagnostic");
  throw new Error(
    `${label} stopped account network; diagnostic=${JSON.stringify(
      diagnostic.ok ? diagnostic.value : { error: errorCode(diagnostic.error) },
    )}`,
  );
}

async function assertNetworkStable(current, label) {
  const deadline = Date.now() + 3_000;
  while (Date.now() < deadline) {
    const currentSnapshot = await snapshot(current);
    if (!["ready", "starting"].includes(currentSnapshot.backend.network.state)) {
      const diagnostic = await captureInvoke(current, "get_space_network_diagnostic");
      throw new Error(
        `${label} became ${currentSnapshot.backend.network.state}; diagnostic=${JSON.stringify(
          diagnostic.ok ? diagnostic.value : { error: errorCode(diagnostic.error) },
        )}`,
      );
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
}

async function inviteMember(owner, target, ownerAccount, targetAccount, spaceId) {
  const { response: invited, roomRevision } = await invokeFreshRoomMutation(
    owner,
    spaceId,
    "Space invite",
    "invite_space_member",
    { targetAccountId: targetAccount.accountId },
  );
  assertGovernanceMutation(invited, "invite", "inserted", roomRevision);
  const incoming = await waitForAcceptableIncomingInvite(
    target,
    spaceId,
    ownerAccount.accountId,
    targetAccount.accountId,
  );
  step("online", "invite", "passed");
  return incoming;
}

async function joinSpace({ owner, target, ownerAccount, targetAccount, spaceId }) {
  const incoming = await inviteMember(owner, target, ownerAccount, targetAccount, spaceId);
  const accepted = await invoke(target, "accept_space_invite", {
    spaceId,
    inviteOperationId: incoming.inviteOperationId,
  });
  assert.ok(["inserted", "already_accepted"].includes(accepted.write));
  step("online", "accept", "passed");
  const { approved, roomRevision } = await approvePendingJoinRequest(
    owner,
    spaceId,
    targetAccount.accountId,
  );
  assert.ok(["inserted", "already_approved"].includes(approved.write));
  assertRevisionAdvanced(approved.roomRevision, roomRevision);
  try {
    await waitForJoinedMembership(target, spaceId, target.client.clientId);
  } catch (error) {
    const [
      provider,
      outgoing,
      requests,
      targetActivity,
      ownerActivity,
      ownerNetwork,
      targetNetwork,
      ownerAccountSync,
      targetAccountSync,
    ] = await Promise.all([
      spaceDetail(owner, spaceId),
      invoke(owner, "get_outgoing_space_invites_page", { cursor: null, limit: 32 }),
      invoke(owner, "get_space_join_requests", { spaceId, cursor: null, limit: 32 }),
      invoke(target, "get_recent_activity"),
      invoke(owner, "get_recent_activity"),
      captureInvoke(owner, "get_space_network_diagnostic", { spaceId }),
      captureInvoke(target, "get_space_network_diagnostic", { spaceId }),
      captureInvoke(owner, "get_account_sync_diagnostic"),
      captureInvoke(target, "get_account_sync_diagnostic"),
    ]);
    const outgoingInvite = outgoing.records.find(
      (record) => record.targetAccountId === targetAccount.accountId,
    );
    const request = requests.records.find(
      (record) => record.requesterAccountId === targetAccount.accountId,
    );
    throw new Error(
      `${String(error)}; provider=${JSON.stringify({
        revision: provider.space.revision,
        usability: provider.space.usability,
        outgoingInvite: outgoingInvite === undefined
          ? null
          : {
              inviteState: outgoingInvite.inviteState,
              inviteDeliveryState: outgoingInvite.inviteDeliveryState,
            },
        joinRequestState: request?.state ?? null,
        targetRoomControlActivity: roomControlActivity(targetActivity),
        ownerRoomControlActivity: roomControlActivity(ownerActivity),
        ownerNetwork: diagnosticValue(ownerNetwork),
        targetNetwork: diagnosticValue(targetNetwork),
        ownerAccountSync: accountSyncDiagnosticValue(ownerAccountSync),
        targetAccountSync: accountSyncDiagnosticValue(targetAccountSync),
      })}`,
    );
  }
}

async function approvePendingJoinRequest(owner, spaceId, requesterAccountId) {
  for (let attempt = 0; attempt < 4; attempt += 1) {
    const joinRequest = await poll("owner did not receive Space join request", async () => {
      const page = await invoke(owner, "get_space_join_requests", {
        spaceId,
        cursor: null,
        limit: 32,
      });
      const request = page.records.find(
        (record) => record.requesterAccountId === requesterAccountId && record.state === "pending",
      );
      return request ? { request, roomRevision: page.spaceRevision } : null;
    });
    const result = await captureInvoke(owner, "approve_space_join_request", {
      spaceId,
      requesterAccountId,
      requestNonce: joinRequest.request.requestNonce,
      expectedRoomRevision: joinRequest.roomRevision,
    });
    if (result.ok) return { approved: result.value, roomRevision: joinRequest.roomRevision };
    if (errorCode(result.error) !== "space_stale_revision") {
      throw new Error(
        `approve_space_join_request failed with backend code ${errorCode(result.error)}`,
      );
    }
  }
  throw new Error("approve_space_join_request exhausted bounded stale-revision retries");
}

function diagnosticValue(result) {
  return result.ok ? result.value : { error: errorCode(result.error) };
}

function isPlainRecord(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function safeCount(value, maximum) {
  return Number.isSafeInteger(value) && value >= 0 && value <= maximum ? value : null;
}

function stableDiagnosticCode(value) {
  if (value === null) return null;
  if (typeof value !== "string" || !/^[a-z0-9_]{1,64}$/u.test(value)) return undefined;
  return value;
}

async function recordFailureDiagnostic(current, spaceId, failureStage, failureKind) {
  const clientId = current.client.clientId;
  const retained = failureDiagnostics.get(clientId);
  if (retained !== undefined) return retained;
  const record = {
    clientId,
    failureStage,
    failureKind,
    aggregateRouteState: "routes_unknown",
  };
  const snapshotResult = await captureInvoke(current, "get_app_snapshot");
  if (snapshotResult.ok) {
    const backend = snapshotResult.value?.backend;
    if (typeof backend?.mailbox?.state === "string") {
      record.mailboxState = backend.mailbox.state;
    }
    if (typeof backend?.contentStorageDegraded === "boolean") {
      record.contentStorageDegraded = backend.contentStorageDegraded;
    }
  }
  const result = await captureInvoke(current, "get_space_network_diagnostic", { spaceId });
  if (result.ok) {
    const diagnostic = result.value;
    const clientLabel = roomDetailClientLabel(current);
    if (diagnostic.spaceProjection !== undefined) {
      roomDetailCorrelation.observePrivateSummary(clientLabel, diagnostic.spaceProjection);
    }
    if (typeof diagnostic.networkState === "string") {
      record.networkState = diagnostic.networkState;
    }
    if (typeof diagnostic.networkFailure === "string") {
      record.networkFailure = diagnostic.networkFailure;
    }
    if (typeof diagnostic.lastRefreshFailure === "string") {
      record.lastRefreshFailure = diagnostic.lastRefreshFailure;
    }
    if (diagnostic.routes !== null && typeof diagnostic.routes === "object") {
      record.routes = diagnostic.routes;
    }
    if (diagnostic.delivery !== null && typeof diagnostic.delivery === "object") {
      record.delivery = diagnostic.delivery;
    }
    if (
      diagnostic.terminalGovernance !== null &&
      typeof diagnostic.terminalGovernance === "object" &&
      !Array.isArray(diagnostic.terminalGovernance)
    ) {
      record.terminalGovernance = Object.fromEntries(
        Object.entries(diagnostic.terminalGovernance).filter(([, value]) => value !== null),
      );
    }
    const roomLive = sanitizeRoomLiveDiagnostic(diagnostic.roomLive);
    if (roomLive !== null) record.roomLive = roomLive;
    const headReannouncements = sanitizeHeadReannouncementOutcomes(diagnostic.metadataSession);
    if (headReannouncements.length > 0) record.headReannouncements = headReannouncements;
    if (Array.isArray(diagnostic.friendPacketRejections)) {
      record.friendPacketRejections = diagnostic.friendPacketRejections;
    }
    const joinedRoutes = diagnostic.routes?.joinedSpacePeerRoutes;
    if (Number.isSafeInteger(joinedRoutes) && joinedRoutes >= 0) {
      record.aggregateRouteState = joinedRoutes === 0 ? "routes_unavailable" : "routes_available";
    }

    if (typeof diagnostic.targetLifecycleState === "string") {
      record.lifecycleState = diagnostic.targetLifecycleState;
    }
    if (typeof diagnostic.targetAuthorityState === "string") {
      record.authorityState = diagnostic.targetAuthorityState;
      if (clientLabel === "D" && diagnostic.targetAuthorityState === "missing_room") {
        roomDetailCorrelation.markExpectedAbsence("D");
      }
    }

    const roomSync = sanitizeSyncDiagnostics(diagnostic.roomSync);
    if (roomSync.length > 0) record.roomSync = roomSync;
    const siblingBootstrap = sanitizeSyncDiagnostics(diagnostic.siblingBootstrap);
    if (siblingBootstrap.length > 0) record.siblingBootstrap = siblingBootstrap;
  }
  const accountSyncResult = await captureInvoke(current, "get_account_sync_diagnostic");
  record.accountSync = accountSyncDiagnosticValue(accountSyncResult);
  if (!failureDiagnostics.has(clientId)) failureDiagnostics.set(clientId, record);
  return failureDiagnostics.get(clientId);
}

function roomControlActivity(activity) {
  return activity.items
    .filter((item) => item.contentType.startsWith("application/vnd.iroh-hub.room-"))
    .map(({ contentType, direction, state, localDelivery }) => ({
      contentType,
      direction,
      state,
      localDelivery,
    }));
}

async function waitForAcceptableIncomingInvite(
  current,
  spaceId,
  inviterAccountId,
  targetAccountId,
) {
  return poll("incoming Space invite did not become acceptable", async () => {
    const incoming = await findIncomingInvite(current, spaceId, inviterAccountId);
    if (incoming === null) return null;
    assert.equal(incoming.targetAccountId, targetAccountId, "incoming invite target changed");
    assert.equal(
      incoming.inviteState,
      "unavailable",
      "fresh recipient unexpectedly had room authority",
    );
    assert.equal(incoming.joinDeliveryState, "not_started");
    assert.equal(incoming.membershipState, "unavailable");
    assert.deepEqual(incoming.allowedActions, ["accept"]);
    return incoming;
  });
}

async function findIncomingInvite(current, spaceId, inviterAccountId) {
  const page = await invoke(current, "get_incoming_space_invites_page", {
    cursor: null,
    limit: 32,
  });
  return page.records.find(
    (record) => record.spaceId === spaceId && record.inviterAccountId === inviterAccountId,
  ) ?? null;
}

async function waitForOutgoingInvite(current, spaceId, targetAccountId, state) {
  return poll(`outgoing Space invite did not become ${state}`, async () => {
    const page = await invoke(current, "get_outgoing_space_invites_page", {
      cursor: null,
      limit: 32,
    });
    return page.records.find(
      (record) =>
        record.spaceId === spaceId &&
        record.targetAccountId === targetAccountId &&
        record.inviteState === state,
    ) ?? null;
  });
}

async function sendMessage(current, spaceId, channelId, text) {
  const { response, roomRevision } = await invokeFreshRoomMutation(
    current,
    spaceId,
    "Space message send",
    "send_space_message",
    {
      channelId,
      text,
      mentionedAccountIds: [],
      attachmentSelectionToken: null,
    },
  );
  assertMutationWrite(response, "inserted", roomRevision);
  assert.equal(response.outboxWrite, "enqueued", "message did not enqueue durable outbox work");
  return response;
}

async function applyAction(current, spaceId, channelId, messageId, action) {
  const { response, roomRevision } = await invokeFreshRoomMutation(
    current,
    spaceId,
    "Space message action",
    "apply_space_message_action",
    { channelId, messageId, action },
  );
  assertMutationWrite(response, "inserted", roomRevision);
  assert.equal(response.outboxWrite, "enqueued", "message action did not enqueue durable outbox work");
  return response;
}

async function assertAllowedAction(current, spaceId, channelId, messageId, action) {
  const history = await invoke(current, "get_space_messages", {
    spaceId,
    channelId,
    cursor: null,
    limit: 100,
  });
  const message = history.messages.find((candidate) => candidate.messageId === messageId);
  assert.ok(message, `message ${messageId} missing before ${action}`);
  assert.ok(
    message.allowedActions.includes(action),
    `message ${messageId} does not allow ${action}`,
  );
}

function findMessage(state, messageId) {
  const message = state.messages.find((candidate) => candidate.messageId === messageId);
  assert.ok(message, `message ${messageId} missing from converged state`);
  return message;
}

async function changeGovernance(current, spaceId, change) {
  const { response, roomRevision } = await invokeFreshRoomMutation(
    current,
    spaceId,
    "Space governance change",
    "change_space_governance",
    { change },
  );
  assertGovernanceMutation(response, change.kind, "inserted", roomRevision);
  return response;
}

async function invokeFreshRoomMutation(current, spaceId, label, command, args) {
  for (let attempt = 0; attempt < 4; attempt += 1) {
    const detail = await waitForReadableSpaceDetail(current, spaceId, label);
    const result = await captureInvoke(current, command, {
      spaceId,
      expectedRoomRevision: detail.space.revision,
      ...args,
    });
    if (result.ok) return { response: result.value, roomRevision: detail.space.revision };
    if (errorCode(result.error) !== "space_stale_revision") {
      const network = await captureInvoke(current, "get_space_network_diagnostic", { spaceId });
      throw new Error(
        `${command} failed with ${describeBackendError(result.error)}; network=${JSON.stringify(diagnosticValue(network))}`,
      );
    }
  }
  throw new Error(`${command} exhausted bounded stale-revision retries`);
}

async function waitForConvergence(
  participants,
  spaceId,
  channelId,
  label,
  expectedMessageIds,
  expectedChannels = [],
  { terminalQueryError = null, settledMetadata = null } = {},
) {
  let failureKind = "query_failed";
  let pollRound = 0;
  let sealedTerminal = null;
  const lastQueryFailures = new Map();
  const lastSuccessfulStates = new Map();
  const setFailureKind = (value) => {
    failureKind = value;
  };
  const convergenceOutcome = (stateResults) => {
    const convergedRound = convergedRoundFromStateResults(
      stateResults.map(({ current, state }) => ({
        clientLabel: roomDetailClientLabel(current),
        state,
      })),
      expectedMessageIds,
      setFailureKind,
    );
    if (convergedRound === null) return null;
    if (settledMetadata === null) {
      return Object.freeze({ convergedRound, settledRound: null });
    }
    const settledRound = createSettledMetadataRound({
      roundOrdinal: pollRound,
      participantStates: convergedRound.participantStates,
      defaultChannelId: settledMetadata.defaultChannelId,
      secondChannelId: settledMetadata.secondChannelId,
      detailAttemptHighWater: settledMetadata.readDetailAttemptHighWater(),
    });
    if (settledRound === null) {
      setFailureKind("state_mismatch");
      return null;
    }
    return Object.freeze({ convergedRound, settledRound });
  };
  try {
    const outcome = await poll(`${label} timed out`, async () => {
      pollRound += 1;
      if (terminalQueryError === null) {
        const stateResults = await Promise.all(
          participants.map(async (current) => {
            try {
              const state = await canonicalState(current, spaceId, channelId);
              lastQueryFailures.delete(current.client.clientId);
              lastSuccessfulStates.set(current.client.clientId, state);
              return { current, state };
            } catch (error) {
              rethrowIfOperationTimeout(error);
              const failure = canonicalQueryFailure(error);
              lastQueryFailures.set(current.client.clientId, failure);
              return { current, state: null };
            }
          }),
        );
        return convergenceOutcome(stateResults);
      }

      const round = await settleOwnedQueryRound(
        participants,
        (current) => canonicalState(current, spaceId, channelId),
        terminalQueryError,
      );
      const stateResults = [];
      let timeoutError = null;
      for (const observation of round.observations) {
        const current = observation.participant;
        if (observation.status === "fulfilled") {
          lastQueryFailures.delete(current.client.clientId);
          lastSuccessfulStates.set(current.client.clientId, observation.value);
          stateResults.push({ current, state: observation.value });
          continue;
        }
        if (timeoutError === null) {
          try {
            rethrowIfOperationTimeout(observation.reason);
          } catch (error) {
            timeoutError = error;
          }
        }
        lastQueryFailures.set(current.client.clientId, canonicalQueryFailure(observation.reason));
        stateResults.push({ current, state: null });
      }
      if (isTerminalRoundOutcome(round)) {
        const clientLabel = roomDetailClientLabel(round.terminal.participant);
        const canonicalDescriptor = classifyCanonicalBackendError(
          round.terminal.reason,
          "detail",
        );
        assert.notEqual(canonicalDescriptor, null, "metadata terminal descriptor is missing");
        sealedTerminal = roomDetailCorrelation.sealMetadataTerminal({
          clientLabel,
          pollRound,
          participantCount: participants.length,
          settledCount: round.observations.length,
          canonicalDescriptor,
        });
        return round;
      }
      if (timeoutError !== null) throw timeoutError;
      return convergenceOutcome(stateResults);
    });
    if (isTerminalRoundOutcome(outcome)) {
      assert.notEqual(sealedTerminal, null, "metadata terminal sentinel was not sealed");
      throw new MetadataTerminalQueryError({
        clientLabel: sealedTerminal.clientLabel,
        pollRound,
        attemptOrdinal: sealedTerminal.attemptOrdinal,
      });
    }
    return convergenceReturnValue(outcome.convergedRound, outcome.settledRound);
  } catch (error) {
    if (error instanceof MetadataTerminalQueryError) throw error;
    await Promise.allSettled(
      participants.map((current) =>
        recordFailureDiagnostic(current, spaceId, "convergence", failureKind)
      ),
    );
    const failures = [...lastQueryFailures]
      .sort(([left], [right]) => left.localeCompare(right))
      .map(([clientId, failure]) => ({ clientId, ...failure }));
    const stateSummary = [...lastSuccessfulStates]
      .sort(([left], [right]) => left.localeCompare(right))
      .map(([clientId, state]) => ({
        clientId,
        revision: state.revision,
        categoryCount: state.categories.length,
        channelCount: state.channels.length,
        messageCount: state.messages.length,
        memberCount: state.members.length,
        banCount: state.bans.length,
        messagePresence: expectedMessageIds.map((messageId) =>
          state.messages.some((message) => message.messageId === messageId)
        ),
        channelPresence: expectedChannels.map((expected) =>
          state.channels.some((channel) => channel.channelId === expected.channelId)
        ),
        nameMatch: expectedChannels.map((expected) =>
          state.channels.some(
            (channel) => channel.channelId === expected.channelId && channel.name === expected.name,
          )
        ),
        positionMatch: expectedChannels.map((expected) =>
          state.channels.some(
            (channel) =>
              channel.channelId === expected.channelId && channel.position === expected.position,
          )
        ),
        archivedMatch: expectedChannels.map((expected) =>
          state.channels.some(
            (channel) =>
              channel.channelId === expected.channelId && channel.archived === expected.archived,
          )
        ),
      }));
    const querySummary = failures.length === 0
      ? ""
      : `; lastQueries=${JSON.stringify(failures)}`;
    const diagnostics = participants
      .map((current) => failureDiagnostics.get(current.client.clientId))
      .filter((diagnostic) => diagnostic !== undefined);
    throw new Error(
      `${label} timed out${querySummary}; stateSummary=${JSON.stringify(stateSummary)}; failureDiagnostics=${JSON.stringify(diagnostics)}`,
    );
  }
}

async function canonicalState(current, spaceId, channelId) {
  const detail = await canonicalInvoke(current, "detail", "get_space_detail", { spaceId });
  const history = await canonicalInvoke(current, "messages", "get_space_messages", {
    spaceId,
    channelId,
    cursor: null,
    limit: 100,
  });
  const roster = await canonicalInvoke(current, "members", "get_space_members", {
    spaceId,
    cursor: null,
    limit: 100,
  });
  if (history.spaceRevision !== detail.space.revision) {
    throw new CanonicalQueryError("messages", "revision_mismatch");
  }
  if (roster.spaceRevision !== detail.space.revision) {
    throw new CanonicalQueryError("members", "revision_mismatch");
  }
  if (history.nextCursor !== null) {
    throw new CanonicalQueryError("messages", "page_truncated");
  }
  if (roster.nextCursor !== null) {
    throw new CanonicalQueryError("members", "page_truncated");
  }
  return {
    revision: detail.space.revision,
    name: detail.space.name,
    visibility: detail.space.visibility,
    categories: detail.space.categories
      .map(({ categoryId, name, position }) => ({ categoryId, name, position }))
      .sort(byId("categoryId")),
    channels: detail.space.channels
      .map(({ channelId: id, name, topic, position, categoryId, archived }) => ({
        channelId: id,
        name,
        topic,
        position,
        categoryId,
        archived,
      }))
      .sort(byPositionThenId("channelId")),
    messages: history.messages.map(
      ({
        messageId,
        authorAccountId,
        createdAtMs,
        logicalOrder,
        text,
        mentionedAccountIds,
        edited,
        deleted,
        pinned,
        reactions,
        threadParentMessageId,
      }) => ({
        messageId,
        authorAccountId,
        createdAtMs,
        logicalOrder,
        text,
        mentionedAccountIds,
        edited,
        deleted,
        pinned,
        reactions,
        threadParentMessageId,
      }),
    ),
    members: roster.members
      .map(({ accountId, role }) => ({ accountId, role }))
      .sort(byId("accountId")),
    bans: roster.bans
      .map(({ accountId, bannedAtOperationId }) => ({ accountId, bannedAtOperationId }))
      .sort(byId("accountId")),
  };
}

async function canonicalInvoke(current, component, command, args) {
  const result = await captureInvoke(current, command, args);
  if (result.ok) return result.value;
  const backendDescriptor = classifyCanonicalBackendError(result.error, component);
  const code = canonicalBackendCode(result.error);
  throw new CanonicalQueryError(component, code, backendDescriptor);
}

function canonicalQueryFailure(error) {
  return error instanceof CanonicalQueryError
    ? { component: error.component, code: error.code }
    : { component: "projection", code: "other" };
}

function canonicalBackendCode(error) {
  const code = errorCode(error);
  return canonicalBackendCodes.has(code) ? code : "other";
}

async function waitForSpaceReady(current, spaceId, label) {
  let failureKind = "query_failed";
  return poll(`${label} Space did not reach Ready`, async () => {
    try {
      const [list, detailResult] = await Promise.all([
        invoke(current, "get_spaces_page", { cursor: null, limit: 32 }),
        captureInvoke(current, "get_space_detail", { spaceId }),
      ]);
      if (!detailResult.ok) {
        failureKind = "query_failed";
        return null;
      }
      const detail = detailResult.value;
      const listed = list.spaces.find((space) => space.spaceId === spaceId);
      failureKind = "not_ready";
      return listed !== undefined &&
        listed.revision === detail.space.revision &&
        listed.usability.access === "locally_usable" &&
        listed.usability.freshness === "current" &&
        detail.space.isMember &&
        detail.space.usability.access === "locally_usable" &&
        detail.space.usability.freshness === "current"
        ? detail
        : null;
    } catch (error) {
      rethrowIfOperationTimeout(error);
      failureKind = "query_failed";
      return null;
    }
  }).catch(() => {
    return recordFailureDiagnostic(current, spaceId, "readiness", failureKind).then(() => {
      throw new Error(`${label} Space did not reach Ready`);
    });
  });
}

async function waitForJoinedMembership(current, spaceId, label) {
  let failureKind = "query_failed";
  return poll(`${label} membership bootstrap did not complete`, async () => {
    try {
      const [list, detailResult, invites] = await Promise.all([
        invoke(current, "get_spaces_page", { cursor: null, limit: 32 }),
        captureInvoke(current, "get_space_detail", { spaceId }),
        invoke(current, "get_incoming_space_invites_page", { cursor: null, limit: 32 }),
      ]);
      if (!detailResult.ok) {
        failureKind = "query_failed";
        return null;
      }
      const listed = list.spaces.find((space) => space.spaceId === spaceId);
      const incoming = invites.records.find((invite) => invite.spaceId === spaceId);
      failureKind = "not_ready";
      return listed !== undefined &&
        listed.revision === detailResult.value.space.revision &&
        detailResult.value.space.isMember &&
        incoming?.joinDeliveryState === "received" &&
        incoming.membershipState === "ready"
        ? detailResult.value
        : null;
    } catch (error) {
      rethrowIfOperationTimeout(error);
      failureKind = "query_failed";
      return null;
    }
  }).catch(() => {
    return recordFailureDiagnostic(current, spaceId, "membership", failureKind).then(() => {
      throw new Error(`${label} membership bootstrap did not complete`);
    });
  });
}

async function waitForSpaceAccessDenied(current, spaceId, label) {
  let lastObservation = null;
  let failureKind = "query_failed";
  return poll(`${label} retained Space read access`, async () => {
    const [detailResult, listResult] = await Promise.all([
      captureInvoke(current, "get_space_detail", { spaceId }),
      captureInvoke(current, "get_spaces_page", { cursor: null, limit: 32 }),
    ]);
    const detailDenied =
      !detailResult.ok &&
      ["space_access_denied", "space_not_found"].includes(errorCode(detailResult.error));
    const listed = listResult.ok
      ? listResult.value.spaces.some((space) => space.spaceId === spaceId)
      : null;
    const detailQueryFailed = !detailResult.ok && !detailDenied;
    failureKind = detailQueryFailed || !listResult.ok ? "query_failed" : "state_mismatch";
    lastObservation = {
      detail: detailResult.ok
        ? {
            state: "available",
            isMember: detailResult.value.space.isMember,
            usability: detailResult.value.space.usability,
          }
        : { state: detailDenied ? "denied" : "query_failed" },
      list: listResult.ok ? { state: "available", listed } : { state: "query_failed" },
    };
    return detailDenied && listResult.ok && listed === false ? true : null;
  }).catch(async (error) => {
    await recordFailureDiagnostic(current, spaceId, "membership", failureKind);
    throw new Error(
      `${label} retained Space read access; last=${JSON.stringify(lastObservation)}; ${String(error)}`,
    );
  });
}

async function waitForContact(current, accountId, state) {
  return poll(`contact ${accountId} did not become ${state}`, async () => {
    const currentSnapshot = await snapshot(current);
    if (currentSnapshot.account.state !== "ready") return null;
    return currentSnapshot.account.contacts.find(
      (contact) => contact.accountId === accountId && contact.state === state,
    ) ?? null;
  });
}

async function waitForNetworkReady(current, label) {
  let lastState = null;
  return poll(`${label} network did not become ready`, async () => {
    const currentSnapshot = await snapshot(current);
    lastState = {
      network: currentSnapshot.backend.network.state,
      mailbox: currentSnapshot.backend.mailbox.state,
      contentStorageDegraded: currentSnapshot.backend.contentStorageDegraded,
    };
    return currentSnapshot.backend.network.state === "ready" ? currentSnapshot : null;
  }).catch((error) => {
    rethrowIfOperationTimeout(error);
    throw new Error(`${label} network did not become ready; last=${JSON.stringify(lastState)}; ${String(error)}`);
  });
}

async function waitForReadyIdentity(current, expectedAccountId, displayName = null) {
  return poll(`${current.client.clientId} account did not become ready`, async () => {
    const currentSnapshot = await snapshot(current);
    if (currentSnapshot.account.state !== "ready") return null;
    if (currentSnapshot.account.accountId !== expectedAccountId) return null;
    if (displayName !== null && currentSnapshot.account.profile?.displayName !== displayName) return null;
    return currentSnapshot.account;
  });
}

async function assertReadyIdentity(clientId) {
  const expected = account(clientId);
  const current = await waitForReadyIdentity(app(clientId), expected.accountId);
  assert.equal(current.deviceId, expected.deviceId, `${clientId} changed device identity after restart`);
  return current;
}

async function relaunchClient(clientId) {
  assert.equal(apps.has(clientId), false, `${clientId} is already running`);
  const client = clientById.get(clientId);
  assert.ok(client, `missing client spec for ${clientId}`);
  const launched = await launchDesktopClient({
    client,
    executable: desktopExecutable,
    chromium,
    startupTimeoutMs,
  });
  apps.set(clientId, launched);
  return launched;
}

async function stopClient(clientId) {
  const current = app(clientId);
  await stopDesktopClient(current);
  apps.delete(clientId);
}

async function stopClients(ids) {
  const unique = [...new Set(ids)].filter((clientId) => apps.has(clientId));
  const settled = await Promise.allSettled(unique.map((clientId) => stopDesktopClient(app(clientId))));
  const failures = [];
  settled.forEach((result, index) => {
    if (result.status === "fulfilled") apps.delete(unique[index]);
    else failures.push(result.reason);
  });
  if (failures.length > 0) throw new AggregateError(failures, "desktop client cleanup failed");
}

async function assertNoPageErrors() {
  await Promise.all([...apps.values()].map((current) => current.page.waitForTimeout(250)));
  for (const current of apps.values()) {
    assert.deepEqual(current.pageErrors, [], `${current.client.clientId} emitted a page error`);
  }
}

async function assertEphemeralSecretsAbsentFromPages() {
  for (const secret of secrets.ephemeralValues()) {
    for (const current of apps.values()) await assertSecretAbsentFromPage(current.page, secret);
  }
}

async function assertEphemeralSecretsAbsentFromRuntime() {
  for (const secret of secrets.ephemeralValues()) {
    await assertBytesAbsentFromDirectory(runtimeOwner.path, secret);
  }
}

async function assertSecretAbsentFromPage(page, secret) {
  const surfaces = await page.evaluate(() => [
    document.body?.innerText ?? "",
    ...Array.from(document.querySelectorAll("input, textarea"), (element) => element.value),
    ...Array.from({ length: localStorage.length }, (_, index) => localStorage.getItem(localStorage.key(index)) ?? ""),
    ...Array.from({ length: sessionStorage.length }, (_, index) => sessionStorage.getItem(sessionStorage.key(index)) ?? ""),
  ]);
  assert.equal(surfaces.some((surface) => surface.includes(secret)), false, "secret remained in page state");
}

async function snapshot(current) {
  return invoke(current, "get_app_snapshot");
}

async function spaceDetail(current, spaceId) {
  return invoke(current, "get_space_detail", { spaceId });
}

async function waitForReadableSpaceDetail(current, spaceId, label) {
  return poll(`${label} projection did not become readable`, async () => {
    const result = await captureInvoke(current, "get_space_detail", { spaceId });
    return result.ok ? result.value : null;
  });
}

async function updateSpaceChannel(current, spaceId, channelId, update) {
  for (let attempt = 0; attempt < 4; attempt += 1) {
    const before = await waitForReadableSpaceDetail(current, spaceId, "Space channel update");
    const result = await captureInvoke(current, "update_space_channel", {
      spaceId,
      channelId,
      expectedRoomRevision: before.space.revision,
      ...update,
    });
    if (result.ok) {
      assertMutationWrite(result.value, "inserted", before.space.revision);
      return result.value;
    }
    if (errorCode(result.error) !== "space_stale_revision") {
      throw new Error(
        `update_space_channel failed with backend code ${errorCode(result.error)}`,
      );
    }
  }
  throw new Error("update_space_channel exhausted bounded stale-revision retries");
}

async function invoke(current, command, args = {}) {
  const result = await captureInvoke(current, command, args);
  if (result.ok) return result.value;
  throw new Error(`${command} failed with ${describeBackendError(result.error)}`);
}

async function expectCommandErrorOneOf(current, command, args, expectedCodes) {
  const result = await captureInvoke(current, command, args);
  assert.equal(result.ok, false, `${command} unexpectedly succeeded`);
  assert.ok(
    expectedCodes.includes(errorCode(result.error)),
    `${command} returned wrong denial code ${errorCode(result.error)}`,
  );
}

async function captureInvoke(current, command, args = {}) {
  const correlationClientLabel = command === "get_space_detail"
    ? roomDetailClientLabel(current)
    : null;
  const correlationAttempt = correlationClientLabel === null
    ? null
    : roomDetailCorrelation.beginAttempt(correlationClientLabel, workflowPhase);
  const attempt = withTimeout(
    current.page.evaluate(
      async ({ command: invokeCommand, args: invokeArgs }) => {
        try {
          return {
            ok: true,
            value: await window.__TAURI_INTERNALS__.invoke(invokeCommand, invokeArgs),
          };
        } catch (error) {
          return { ok: false, error };
        }
      },
      { command, args },
    ),
    invokeTimeoutMs,
    `${command} IPC timed out`,
  );
  if (correlationClientLabel === null) return attempt;

  try {
    const result = await attempt;
    const processAlive = desktopProcessAlive(current);
    roomDetailCorrelation.finishAttempt(correlationAttempt, {
      result,
      processAlive,
      windowOrIpcState: roomDetailWindowOrIpcState(current, processAlive),
    });
    return result;
  } catch (error) {
    const processAlive = desktopProcessAlive(current);
    roomDetailCorrelation.finishAttempt(correlationAttempt, {
      thrown: error,
      processAlive,
      windowOrIpcState: roomDetailWindowOrIpcState(current, processAlive),
    });
    throw error;
  }
}

function roomDetailClientLabel(current) {
  const label = roomDetailClientLabels.get(current.client.clientId);
  assert.notEqual(label, undefined, "room-detail client label is missing");
  return label;
}

function desktopProcessAlive(current) {
  return current.child.exitCode === null && current.child.signalCode === null;
}

function roomDetailWindowOrIpcState(current, processAlive) {
  if (!processAlive) return "process_exited";
  if (typeof current.page?.isClosed !== "function") return "unknown";
  return current.page.isClosed() ? "closed" : "open";
}

function errorCode(error) {
  return typeof error === "object" && error !== null && "code" in error
    ? String(error.code)
    : "backend_unavailable";
}

function describeBackendError(error) {
  const diagnostic =
    typeof error === "object" && error !== null && "diagnostic" in error
      ? String(error.diagnostic)
      : null;
  return diagnostic === null
    ? `backend code ${errorCode(error)}`
    : `backend code ${errorCode(error)}; diagnostic=${diagnostic}`;
}

async function poll(message, operation, timeoutMs = workflowTimeoutMs) {
  return pollUntil(operation, { message, timeoutMs, intervalMs: 500 });
}

function byId(key) {
  return (left, right) => left[key].localeCompare(right[key]);
}

function byPositionThenId(key) {
  return (left, right) => left.position - right.position || left[key].localeCompare(right[key]);
}

function assertMutationWrite(response, expectedWrite, previousRevision = null) {
  assert.equal(response.write, expectedWrite, "mutation returned unexpected durable write");
  if (previousRevision !== null) assertRevisionAdvanced(response.roomRevision, previousRevision);
}

function assertGovernanceMutation(
  response,
  expectedAction,
  expectedWrite,
  previousRevision = null,
) {
  assertMutationWrite(response, expectedWrite, previousRevision);
  assert.equal(response.action, expectedAction, "governance mutation returned wrong action");
}

function assertRevisionAdvanced(actual, previous) {
  assert.ok(BigInt(actual) > BigInt(previous), "mutation did not advance room revision");
}

function parseWorkflowTimeout(value) {
  if (value === undefined) return 300_000;
  const timeout = Number(value);
  assert.ok(
    Number.isSafeInteger(timeout) && timeout >= 30_000 && timeout <= 300_000,
    "Spaces workflow timeout must be within 30000..=300000 ms",
  );
  return timeout;
}

function step(phase, action, status) {
  evidence.steps.push({ phase, action, status });
}
