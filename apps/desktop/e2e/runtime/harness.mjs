import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import {
  access,
  lstat,
  mkdtemp,
  mkdir,
  readFile,
  readdir,
  realpath,
  rename,
  rm,
  unlink,
  writeFile,
} from "node:fs/promises";
import { existsSync, readFileSync, readdirSync, readlinkSync } from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

import { sanitizeRoomDetailCorrelationTrace } from "./room-detail-correlation.mjs";
import { sanitizeSettledMetadataEvidence } from "./settled-metadata-evidence.mjs";
import { sanitizeFirstMessageCorrelationEvidence } from "./first-message-correlation.mjs";
import { validateGovernanceSyncCorrelationEvidence } from "./governance-sync-correlation.mjs";
import { sanitizeMemberActionFailureEvidence } from "./member-action-failure-evidence.mjs";

export { sanitizeRoomDetailCorrelationTrace } from "./room-detail-correlation.mjs";
export { sanitizeFirstMessageCorrelationEvidence } from "./first-message-correlation.mjs";

const MIN_CLIENTS = 3;
const MAX_CLIENTS = 5;
const MAX_EVIDENCE_BYTES = 1_048_576;
const MAX_EVIDENCE_STRING_BYTES = 16_384;
const WEBDRIVER_STARTUP_SCRIPT_TIMEOUT_MS = 5_000;
const WEBDRIVER_SCRIPT_TIMEOUT_MS = 300_000;
const SECRET_SCAN_MAX_READ_RETRIES = 20;
const SECRET_SCAN_RETRY_DELAY_MS = 100;
const RUNTIME_MARKER = ".hub-runtime-owner";
const JOB_SUPERVISOR = path.join(path.dirname(fileURLToPath(import.meta.url)), "job-supervisor.ps1");
const FORBIDDEN_EVIDENCE_KEY =
  /^(?:account(?:Id|_id)?|client_id|device(?:Id|_id)?|room(?:Id|_id)?|channel(?:Id|_id)?|message(?:Id|_id)?|endpoint(?:Id|_id)?|address|(?:output)?Path|mnemonic|seed(?:Words)?|backup(?:Words)?|password|private(?:Key)?|secret(?:Key)?|nonce|token|key|log|(?:backend)?Error|digest)$/iu;
const ALLOWED_EVIDENCE_STRING_KEY =
  /^(?:action|aggregateRouteState|authorityState|clientId|diagnosticReason|diagnosticStatus|direction|failureKind|failureStage|lastRefreshFailure|lifecycleState|mailboxState|networkFailure|networkState|outcome|phase|retryReason|sendState|status)$/u;
const ALLOWED_EVIDENCE_NUMBER_KEY =
  /^(?:failureCode|launches)$/u;
const ALLOWED_EVIDENCE_BOOLEAN_KEY = /^(?:complete|contentStorageDegraded|success)$/u;
const ALLOWED_EVIDENCE_CONTAINER_KEY =
  /^(?:accountSync|clients|delivery|failureDiagnostics|friendPacketRejections|headReannouncements|roomLive|roomSync|routes|siblingBootstrap|steps|terminalGovernance)$/u;
const HEAD_REANNOUNCEMENT_OUTCOMES = new Set([
  "prepare_unavailable",
  "manager_unavailable",
  "no_selected_session",
  "send_failed",
  "sent",
]);
const METADATA_CORRELATION_EVENT_KEYS = new Set([
  "eventSequence",
  "relativeTimeBucket",
  "clientLabel",
  "roomPseudonym",
  "metadataOperationPseudonym",
  "metadataHeadPseudonym",
  "channelMetadataGenerationOrRevision",
  "localRoomRevision",
  "remoteAdvertisedRoomRevision",
  "accountManifestGeneration",
  "canonicalRouteGeneration",
  "canonicalRouteDigestPrefix",
  "canonicalRouteExpiryBucket",
  "scopedProviderSequence",
  "scopedRouteMatchesCanonical",
  "lifecycleStateBefore",
  "lifecycleTransition",
  "lifecycleStateAfter",
  "selectionTrigger",
  "candidateCount",
  "candidateDisposition",
  "selectedCandidatePseudonym",
  "workerState",
  "sessionState",
  "connectOutcome",
  "alpnOutcome",
  "hubAuthorizationOutcome",
  "authorityConflictVariant",
  "joinedLifecycleAttemptPseudonym",
  "roomSyncSessionPseudonym",
  "invalidationScope",
  "sourceInvalidationSequence",
  "roomSyncWorkIdPseudonym",
  "roomSyncTrigger",
  "roomSyncOutcome",
  "metadataHeadSeen",
  "metadataChangeSeen",
  "metadataCommitOutcome",
  "projectionInvalidationOutcome",
  "visibleChannelCount",
]);
const METADATA_CORRELATION_DECIMAL_KEYS = new Set([
  "eventSequence",
  "channelMetadataGenerationOrRevision",
  "localRoomRevision",
  "remoteAdvertisedRoomRevision",
  "accountManifestGeneration",
  "canonicalRouteGeneration",
  "scopedProviderSequence",
  "sourceInvalidationSequence",
]);
const METADATA_CORRELATION_PSEUDONYM_KEYS = new Set([
  "roomPseudonym",
  "metadataOperationPseudonym",
  "metadataHeadPseudonym",
  "canonicalRouteDigestPrefix",
  "selectedCandidatePseudonym",
  "joinedLifecycleAttemptPseudonym",
  "roomSyncSessionPseudonym",
  "roomSyncWorkIdPseudonym",
]);
const METADATA_CORRELATION_BOOLEAN_KEYS = new Set([
  "scopedRouteMatchesCanonical",
  "metadataHeadSeen",
  "metadataChangeSeen",
]);
const METADATA_CORRELATION_NUMBER_KEYS = new Set([
  "relativeTimeBucket",
  "canonicalRouteExpiryBucket",
  "candidateCount",
  "visibleChannelCount",
]);
const ALLOWED_EVIDENCE_STRING = /^[a-zA-Z0-9._:@/+\-=]{1,512}$/u;
const ROUTE_COUNTER_KEYS = new Set([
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
]);
const ACCOUNT_SYNC_TRIGGERS = new Set([
  "startup",
  "account_mutation",
  "interval",
  "route_upsert",
  "recovery_coalesced",
]);
const ACCOUNT_SYNC_FAILURE_COUNTER_KEYS = new Set([
  "localStateFailures",
  "routeUnavailableFailures",
  "peerAuthorityFailures",
  "catalogFailures",
  "peerGovernanceFailures",
  "deviceSyncFailures",
  "manifestRefreshFailures",
  "runtimeTaskFailures",
  "attemptTimeoutFailures",
]);
const ROOM_LIVE_DIAGNOSTIC_COUNT_KEYS = new Set([
  "connectedWorkers",
  "selectedExternalPeers",
  "selectedExternalRooms",
  "prewarmRuns",
  "prewarmRoomsConsidered",
  "prewarmDirectoryCandidates",
  "prewarmRetryIneligible",
  "prewarmDirectoryPeers",
  "prewarmDirectoryFailures",
  "prewarmDialReady",
  "prewarmDialPending",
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
]);
const SYNC_DIAGNOSTIC_FIELDS = new Set([
  "direction",
  "outcome",
  "retryReason",
  "failureCode",
]);
const ROOM_LIVE_DIRECTORY_FAILURES = new Set([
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
const DELIVERY_RETRY_COUNTER_KEYS = new Set([
  "routesConsidered",
  "attempted",
  "delivered",
  "deferred",
  "unsupported",
  "mailboxAcknowledged",
  "mailboxFailed",
  "failedRoutes",
  "roomInvitesPlanned",
  "roomInvitesReady",
  "roomInvitesTerminal",
  "roomInvitesDeferred",
  "roomInvitesAttempted",
  "roomInvitesDelivered",
  "roomInvitesFailed",
  "roomInvitesMailboxAcknowledged",
  "roomInvitesMailboxFailed",
  "roomJoinRequestsPlanned",
  "roomJoinRequestsReady",
  "roomJoinRequestsTerminal",
  "roomJoinRequestsDeferred",
  "roomJoinRequestsAttempted",
  "roomJoinRequestsDelivered",
  "roomJoinRequestsFailed",
  "roomJoinRequestsMailboxAcknowledged",
  "roomJoinRequestsMailboxFailed",
  "roomJoinGrantsPlanned",
  "roomJoinGrantsReady",
  "roomJoinGrantsTerminal",
  "roomJoinGrantsDeferred",
  "roomJoinGrantsAttempted",
  "roomJoinGrantsDelivered",
  "roomJoinGrantsFailed",
  "roomJoinGrantsMailboxAcknowledged",
  "roomJoinGrantsMailboxFailed",
  "exactBackoffWaiting",
  "representativeBackoffAttemptCount",
]);
const DELIVERY_RETRY_CODE_KEYS = new Set([
  "representativeFailureCode",
  "retainedFailureCode",
]);
const DELIVERY_RETRY_LANE_KEYS = new Set([
  "representativeBackoffLane",
  "representativeFailureLane",
  "retainedFailureLane",
]);
const DELIVERY_RETRY_STAGE_KEYS = new Set([
  "representativeFailureStage",
  "retainedFailureStage",
]);
const DELIVERY_RETRY_LANES = new Set([
  "generic",
  "room_invite",
  "room_join_request",
  "room_join_grant",
]);
const DELIVERY_RETRY_STAGES = new Set([
  "route_authority",
  "connect",
  "stream",
  "frame",
  "resource",
  "timeout",
  "receipt_settlement",
]);
const DELIVERY_RETRY_DEADLINES = new Set([
  "within_30_seconds",
  "within_2_minutes",
  "within_5_minutes",
  "later",
]);
const DELIVERY_RETRY_TRIGGERS = new Set([
  "startup",
  "interval",
  "endpoint_address_changed",
  "recovery_coalesced",
  "manual",
]);
const TERMINAL_GOVERNANCE_U32_KEYS = new Set([
  "recordsConsidered",
  "deferred",
  "backoffWaiting",
  "representativeBackoffAttemptCount",
  "claimed",
  "casConflicts",
  "succeeded",
  "failed",
  "routeAuthorityFailed",
  "connectFailed",
  "sessionSyncAdmissionFailed",
  "receiptSettlementFailed",
  "timedOut",
  "taskFailed",
  "outgoingConsidered",
  "acceptanceConsidered",
  "outgoingTimedOut",
  "acceptanceTimedOut",
  "outgoingTaskFailed",
  "acceptanceTaskFailed",
]);
const TERMINAL_GOVERNANCE_DRIVER_CODE_KEYS = new Set([
  "outgoingFailureCode",
  "acceptanceFailureCode",
  "retainedFailureCode",
]);
const TERMINAL_GOVERNANCE_STAGE_KEYS = new Set([
  "outgoingFailureStage",
  "acceptanceFailureStage",
  "retainedFailureStage",
]);
const TERMINAL_GOVERNANCE_LANE_KEYS = new Set([
  "representativeBackoffLane",
  "retainedFailureLane",
]);
const TERMINAL_GOVERNANCE_LANES = new Set(["outgoing", "acceptance"]);
const TERMINAL_GOVERNANCE_DEADLINES = new Set([
  "within_30_seconds",
  "within_2_minutes",
  "within_5_minutes",
  "later",
]);
const TERMINAL_GOVERNANCE_RETAINED_FAILURE_KINDS = new Set([
  "driver",
  "timed_out",
  "task_failed",
  "runtime",
]);
const TERMINAL_GOVERNANCE_TRIGGERS = new Set(["startup", "interval", "wake", "manual"]);
const FRIEND_PACKET_FAILURE_FAMILIES = new Set([
  "carrier",
  "manifest_proof",
  "sender_authority",
  "transport_binding",
  "packet_crypto",
  "payload",
  "durable_ingress",
  "local_authority",
  "receipt",
]);
const TERMINAL_GOVERNANCE_STAGES = new Set([
  "route_authority",
  "connect",
  "session_sync_admission",
  "receipt_settlement",
]);
const EVIDENCE_ENUMS = Object.freeze({
  action: new Set([
    "accept", "approve", "archive_channel", "ban_member", "bootstrap", "create",
    "create_channel", "delete_message", "deny", "edit_message", "invite", "pair",
    "pin", "react", "remove_member", "restart", "revoke_invite", "send_message",
    "sync", "update_channel",
  ]),
  phase: new Set(["offline", "online", "reconnect", "restart", "setup", "teardown"]),
  status: new Set(["converged", "denied", "failed", "passed", "pending", "ready", "synced", "unavailable"]),
  diagnosticStatus: new Set(["available", "unavailable"]),
  diagnosticReason: new Set([
    "captured", "invoke_failed", "panel_missing", "shape_rejected", "space_id_invalid",
  ]),
  sendState: new Set([
    "not_started", "ready", "locally_authored", "explicit_alert", "pending_timeout", "unchanged",
  ]),
  networkState: new Set([
    "unconfigured", "waiting_for_account", "starting", "ready", "error", "stopped",
  ]),
  mailboxState: new Set(["disabled", "starting", "ready", "degraded", "stopped"]),
  lifecycleState: new Set([
    "known", "bootstrap_pending", "locally_verified_stale", "catching_up", "ready", "degraded",
    "unavailable", "revoked",
  ]),
  authorityState: new Set([
    "current", "stale_account_authority", "missing_room", "installing", "quarantined",
    "revision_changed", "unavailable",
  ]),
  aggregateRouteState: new Set(["routes_available", "routes_unavailable", "routes_unknown"]),
  failureStage: new Set(["convergence", "membership", "readiness", "workflow"]),
  failureKind: new Set(["state_mismatch", "query_failed", "not_ready", "workflow_failed"]),
  retryReason: new Set(["retry_scheduled"]),
  trigger: new Set([
    "startup", "interval", "endpoint_address_changed", "recovery_coalesced", "manual",
  ]),
  direction: new Set(["inbound", "outbound", "internal"]),
  outcome: new Set([
    "connected", "accepted", "rejected", "malformed", "invalid_signature", "timed_out",
    "rate_limited", "retry_scheduled", "transport_error", "progress", "completed", "cancelled",
    "authority_recovery_required", "authority_unavailable", "authority_conflict",
  ]),
});
const EVIDENCE_VALUE_PATTERNS = Object.freeze({
  clientId: /^[a-z][a-z0-9-]{0,31}$/u,
  lastRefreshFailure: /^[a-z][a-z0-9_]{0,127}$/u,
  networkFailure: /^[a-z][a-z0-9_]{0,127}$/u,
});
const reservedCdpPorts = new Set();
const runtimeOwners = new WeakMap();
const IS_LINUX = process.platform === "linux";
const NETWORK_MODE = process.env.HUB_E2E_NETWORK_MODE ?? "local";

assert.ok(
  NETWORK_MODE === "local" || NETWORK_MODE === "public",
  "HUB_E2E_NETWORK_MODE must be local or public",
);

export class RuntimeOperationTimeoutError extends Error {
  constructor(message) {
    super(message);
    this.name = "RuntimeOperationTimeoutError";
  }
}

export class PollDeadlineError extends Error {
  constructor(message) {
    super(message);
    this.name = "PollDeadlineError";
  }
}

export function rethrowIfOperationTimeout(error) {
  if (error instanceof RuntimeOperationTimeoutError) throw error;
}

export function withTimeout(promise, timeoutMs, message) {
  assert.ok(Number.isSafeInteger(timeoutMs) && timeoutMs > 0, "timeout must be positive");
  let timer;
  return Promise.race([
    promise,
    new Promise((_, reject) => {
      timer = setTimeout(() => reject(new RuntimeOperationTimeoutError(message)), timeoutMs);
    }),
  ]).finally(() => clearTimeout(timer));
}

export async function pollUntil(
  operation,
  { message, timeoutMs, intervalMs = 100, shouldRetryError = () => true },
) {
  assert.equal(typeof operation, "function", "poll operation must be a function");
  assert.equal(typeof message, "string", "poll message must be a string");
  assert.ok(Number.isSafeInteger(timeoutMs) && timeoutMs > 0, "poll timeout must be positive");
  assert.ok(Number.isSafeInteger(intervalMs) && intervalMs >= 0, "poll interval must be non-negative");
  assert.equal(typeof shouldRetryError, "function", "poll error policy must be a function");
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  while (Date.now() < deadline) {
    const remainingMs = deadline - Date.now();
    if (remainingMs <= 0) break;
    try {
      const result = await withTimeout(Promise.resolve().then(operation), remainingMs, message);
      if (result) return result;
      lastError = null;
    } catch (error) {
      rethrowIfOperationTimeout(error);
      if (!shouldRetryError(error)) throw error;
      lastError = error;
    }
    const delayMs = Math.min(intervalMs, Math.max(0, deadline - Date.now()));
    if (delayMs > 0) await delay(delayMs);
  }
  if (lastError !== null) throw lastError;
  throw new PollDeadlineError(message);
}

export async function nullOnRetryableFailure(promise) {
  try {
    return await promise;
  } catch (error) {
    rethrowIfOperationTimeout(error);
    return null;
  }
}

export async function createRuntimeRoot(prefix = "hub-desktop-runtime-") {
  assert.match(prefix, /^hub-[a-z0-9-]+-$/u, "invalid runtime root prefix");
  const runtimePath = await mkdtemp(path.join(os.tmpdir(), prefix));
  const token = randomUUID();
  await writeFile(path.join(runtimePath, RUNTIME_MARKER), token, { flag: "wx" });
  const owner = Object.freeze({ path: runtimePath, token });
  runtimeOwners.set(owner, {
    activeProcesses: new Set(),
    pendingLaunches: 0,
    phase: "active",
    tombstone: null,
  });
  return owner;
}

export async function prepareRuntimeClients(owner, clientIds) {
  const safeRoot = await assertOwnedRuntimeRoot(owner);
  assert.ok(
    Array.isArray(clientIds) &&
      clientIds.length >= MIN_CLIENTS &&
      clientIds.length <= MAX_CLIENTS,
    `runtime harness requires ${MIN_CLIENTS}-${MAX_CLIENTS} clients`,
  );
  const uniqueIds = new Set(clientIds);
  assert.equal(uniqueIds.size, clientIds.length, "runtime client ids must be unique");
  const clients = clientIds.map((clientId) => {
    assert.match(clientId, /^[a-z][a-z0-9-]{0,31}$/u, "invalid runtime client id");
    const clientRoot = path.join(safeRoot, "clients", clientId);
    return {
      clientId,
      dataDir: path.join(clientRoot, "data"),
      owner,
      runtimeDir: clientRoot,
      webviewDir: path.join(clientRoot, "webview"),
      xdgCacheDir: path.join(clientRoot, "xdg-cache"),
      xdgConfigDir: path.join(clientRoot, "xdg-config"),
      xdgDataDir: path.join(clientRoot, "xdg-data"),
      xdgStateDir: path.join(clientRoot, "xdg-state"),
      launches: 0,
    };
  });
  assertDistinctPaths(
    clients.flatMap((client) => [
      client.dataDir,
      client.webviewDir,
      client.xdgCacheDir,
      client.xdgConfigDir,
      client.xdgDataDir,
      client.xdgStateDir,
    ]),
  );
  await Promise.all(
    clients.flatMap((client) => [
      mkdir(client.dataDir, { recursive: true }),
      mkdir(client.webviewDir, { recursive: true }),
      mkdir(client.xdgCacheDir, { recursive: true }),
      mkdir(client.xdgConfigDir, { recursive: true }),
      mkdir(client.xdgDataDir, { recursive: true }),
      mkdir(client.xdgStateDir, { recursive: true }),
    ]),
  );
  return clients;
}

export async function launchDesktopClient({
  client,
  executable,
  mailboxConfig,
  chromium,
  startupTimeoutMs = 60_000,
  extraEnv = {},
}) {
  assert.ok(client !== null && typeof client === "object", "client spec is required");
  const expectedExe = path.resolve(executable);
  const mailboxPath =
    mailboxConfig !== null && mailboxConfig !== undefined ? path.resolve(mailboxConfig) : null;
  await access(expectedExe);
  const ownerState = beginOwnerLaunch(client.owner);
  let reservation;
  let ownedProcess;
  try {
    reservation = await reserveLoopbackPort();
    const port = reservation.port;
    const env = { ...process.env, ...extraEnv };
    delete env.HUB_NETWORK_DISABLED;
    delete env.HUB_DEFAULT_MAILBOX_CONFIG;
    delete env.HUB_NETWORK_LOCAL_ONLY;
    Object.assign(env, {
      HUB_DATA_DIR: client.dataDir,
    });
    if (NETWORK_MODE === "local") env.HUB_NETWORK_LOCAL_ONLY = "1";
    if (IS_LINUX) {
      Object.assign(env, {
        TAURI_WEBDRIVER_PORT: String(port),
        XDG_CACHE_HOME: client.xdgCacheDir,
        XDG_CONFIG_HOME: client.xdgConfigDir,
        XDG_DATA_HOME: client.xdgDataDir,
        XDG_STATE_HOME: client.xdgStateDir,
      });
      if (
        env.WAYLAND_DISPLAY &&
        existsSync("/proc/driver/nvidia/version") &&
        env.__NV_DISABLE_EXPLICIT_SYNC === undefined
      ) {
        env.__NV_DISABLE_EXPLICIT_SYNC = "1";
      }
    } else {
      Object.assign(env, {
        WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port} --lang=en-US`,
        WEBVIEW2_USER_DATA_FOLDER: client.webviewDir,
      });
    }
    if (mailboxPath !== null) env.HUB_DEFAULT_MAILBOX_CONFIG = mailboxPath;
    await reservation.release();
    ownedProcess = await launchOwnedProcess({
      executable: expectedExe,
      argv: [],
      env,
      startupTimeoutMs,
    });
    ownerState.activeProcesses.add(ownedProcess.child);
  } catch (error) {
    const cleanupErrors = [];
    try {
      await reservation?.release();
    } catch (cleanupError) {
      cleanupErrors.push(cleanupError);
    }
    ownerState.pendingLaunches -= 1;
    if (cleanupErrors.length > 0) {
      throw new AggregateError([error, ...cleanupErrors], "desktop launch preparation cleanup failed");
    }
    throw error;
  }
  ownerState.pendingLaunches -= 1;
  const port = reservation.port;
  client.launches += 1;
  const label = `${client.clientId} launch ${client.launches}`;
  const endpoint = `http://127.0.0.1:${port}`;
  const { child, appPid } = ownedProcess;
  let browser = null;
  try {
    await waitFor(async () => {
      if (child.exitCode !== null) {
        throw new Error(`${label} exited before automation initialized`);
      }
      try {
        return (
          await fetch(IS_LINUX ? `${endpoint}/status` : `${endpoint}/json/version`, {
            signal: AbortSignal.timeout(1_000),
          })
        ).ok;
      } catch {
        return false;
      }
    }, startupTimeoutMs, `${label} automation endpoint did not start`);
    const pageErrors = [];
    assertLoopbackPortOwnedByJob(port, IS_LINUX ? appPid : ownedProcess.jobName);
    let page;
    if (IS_LINUX) {
      browser = await connectLinuxWebDriver(endpoint, pageErrors);
      page = browser.page;
      await waitFor(
        async () => {
          if (child.exitCode !== null) {
            throw new Error(`${label} exited while its page initialized`);
          }
          try {
            return await page.evaluate(
              () => typeof window.__TAURI_INTERNALS__?.invoke === "function",
            );
          } catch {
            return false;
          }
        },
        startupTimeoutMs,
        `${label} did not expose the Tauri invoke bridge`,
      );
      await browser.setWorkflowScriptTimeout();
      await browser.installPageErrorProbe();
    } else {
      browser = await chromium.connectOverCDP(endpoint);
      const context = browser.contexts()[0];
      assert.ok(context, `${label} did not expose a WebView2 context`);
      page = null;
      await waitFor(async () => {
        if (child.exitCode !== null) {
          throw new Error(`${label} exited while its page initialized`);
        }
        for (const candidate of context.pages()) {
          if (candidate.isClosed()) continue;
          try {
            if (
              await candidate.evaluate(
                () => typeof window.__TAURI_INTERNALS__?.invoke === "function",
              )
            ) {
              page = candidate;
              return true;
            }
          } catch {
            // WebView navigation can replace the execution context during startup.
          }
        }
        return false;
      }, startupTimeoutMs, `${label} did not expose the Tauri invoke bridge`);
      page.on("pageerror", (error) => pageErrors.push(String(error)));
    }
    return {
      browser,
      appPid,
      child,
      client,
      endpoint,
      expectedExe,
      label,
      page,
      pageErrors,
      port,
    };
  } catch (error) {
    const cleanupErrors = [];
    try {
      await browser?.close();
    } catch (cleanupError) {
      cleanupErrors.push(cleanupError);
    }
    try {
      await terminateOwnedProcess(child, label);
    } catch (cleanupError) {
      cleanupErrors.push(cleanupError);
    }
    if (child.exitCode !== null || child.signalCode !== null) {
      ownerState.activeProcesses.delete(child);
    }
    if (cleanupErrors.length > 0) {
      throw new AggregateError([error, ...cleanupErrors], `${label} startup and cleanup failed`);
    }
    throw error;
  }
}

export async function stopDesktopClient(app) {
  const failures = [];
  try {
    await app.browser?.close();
  } catch (error) {
    failures.push(error);
  }
  try {
    await terminateOwnedProcess(app.child, app.label);
  } catch (error) {
    failures.push(error);
  }
  if (app.child.exitCode !== null || app.child.signalCode !== null) {
    getOwnerState(app.client.owner).activeProcesses.delete(app.child);
  }
  if (failures.length > 0) {
    throw new AggregateError(failures, `${app.label} cleanup failed`);
  }
}

export async function launchDesktopClients({ clients, ...options }) {
  const settled = await Promise.allSettled(
    clients.map((client) => launchDesktopClient({ ...options, client })),
  );
  const apps = settled.flatMap((result) => (result.status === "fulfilled" ? [result.value] : []));
  const failures = settled.flatMap((result) =>
    result.status === "rejected" ? [result.reason] : [],
  );
  if (failures.length === 0) return apps;
  const cleanup = await Promise.allSettled(apps.map(stopDesktopClient));
  const cleanupFailures = cleanup.flatMap((result) =>
    result.status === "rejected" ? [result.reason] : [],
  );
  throw new AggregateError(
    [...failures, ...cleanupFailures],
    "desktop client batch startup failed and fulfilled launches were rolled back",
  );
}

export async function launchOwnedProcess({
  executable,
  argv = [],
  env = process.env,
  startupTimeoutMs = 10_000,
}) {
  const expectedExe = path.resolve(executable);
  await access(expectedExe);
  assert.ok(Array.isArray(argv) && argv.every((value) => typeof value === "string"));
  if (IS_LINUX) {
    const child = spawn(expectedExe, argv, {
      detached: true,
      env,
      stdio: "ignore",
    });
    assert.ok(Number.isInteger(child.pid) && child.pid > 0, "desktop process returned invalid pid");
    return { appPid: child.pid, child, jobName: child.pid };
  }
  const encodedArguments = Buffer.from(JSON.stringify(argv), "utf8").toString("base64");
  const jobName = `HubRuntime-${randomUUID()}`;
  const child = spawn(
    "powershell.exe",
    [
      "-NoProfile",
      "-NonInteractive",
      "-ExecutionPolicy",
      "Bypass",
      "-File",
      path.resolve(JOB_SUPERVISOR),
      "-Executable",
      expectedExe,
      "-ArgumentsJsonBase64",
      encodedArguments,
      "-JobName",
      jobName,
    ],
    { env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true },
  );
  try {
    const ready = await readSupervisorReady(child, startupTimeoutMs);
    assert.ok(Number.isInteger(ready.pid) && ready.pid > 0, "job supervisor returned invalid pid");
    return { appPid: ready.pid, child, jobName };
  } catch (error) {
    const cleanupErrors = [];
    if (child.exitCode === null && child.signalCode === null && !child.kill()) {
      cleanupErrors.push(new Error("job supervisor handle could not be terminated"));
    }
    try {
      await waitForExit(child, 5_000, "job supervisor did not exit after startup failure");
    } catch (cleanupError) {
      cleanupErrors.push(cleanupError);
    }
    if (cleanupErrors.length > 0) {
      throw new AggregateError([error, ...cleanupErrors], "job supervisor startup cleanup failed");
    }
    throw error;
  }
}

export async function terminateOwnedProcess(child, label) {
  if (IS_LINUX) {
    assert.ok(Number.isInteger(child.pid) && child.pid > 0, `${label} process has no pid`);
    await terminateLinuxProcessGroup(child, label);
    return;
  }
  if (child.exitCode !== null || child.signalCode !== null) return;
  assert.ok(Number.isInteger(child.pid) && child.pid > 0, `${label} process has no pid`);
  assert.equal(child.kill(), true, `${label} supervisor handle could not be terminated`);
  await waitForExit(child, 5_000, `${label} job supervisor did not exit`);
}

export function assertLoopbackPortOwnedByJob(port, jobName) {
  if (IS_LINUX) {
    assert.ok(Number.isInteger(jobName) && jobName > 0, "Linux app pid is invalid");
    const inode = findLoopbackListenerInode(port);
    const sockets = new Set(
      readdirSync(`/proc/${jobName}/fd`).map((entry) => {
        try {
          return readlinkSync(`/proc/${jobName}/fd/${entry}`);
        } catch (error) {
          if (error?.code === "ENOENT") return "";
          throw error;
        }
      }),
    );
    assert.equal(
      sockets.has(`socket:[${inode}]`),
      true,
      "runtime WebDriver listener ownership failed: listener is outside owned app process",
    );
    return;
  }
  const source = [
    "using System;",
    "using System.ComponentModel;",
    "using System.Runtime.InteropServices;",
    "public static class HubJobMembership {",
    "[DllImport(\"kernel32.dll\", CharSet=CharSet.Unicode, SetLastError=true)] static extern IntPtr OpenJobObject(uint access, bool inherit, string name);",
    "[DllImport(\"kernel32.dll\", SetLastError=true)] static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);",
    "[DllImport(\"kernel32.dll\", SetLastError=true)] static extern bool IsProcessInJob(IntPtr process, IntPtr job, out bool result);",
    "[DllImport(\"kernel32.dll\")] static extern bool CloseHandle(IntPtr handle);",
    "public static bool Check(string name, uint pid) { IntPtr job=OpenJobObject(4,false,name); if(job==IntPtr.Zero) throw new Win32Exception(); IntPtr process=OpenProcess(0x1000,false,pid); if(process==IntPtr.Zero){CloseHandle(job);throw new Win32Exception();} try{bool member; if(!IsProcessInJob(process,job,out member))throw new Win32Exception(); return member;} finally{CloseHandle(process);CloseHandle(job);} }",
    "}",
  ].join("\n");
  const encodedSource = Buffer.from(source, "utf8").toString("base64");
  const script = [
    `$connection = Get-NetTCPConnection -LocalAddress 127.0.0.1 -LocalPort ${port} -State Listen -ErrorAction Stop | Select-Object -First 1`,
    "if ($null -eq $connection) { throw 'CDP listener is missing' }",
    `$source = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('${encodedSource}'))`,
    "Add-Type -TypeDefinition $source -Language CSharp",
    `if (-not [HubJobMembership]::Check('${jobName}', [uint32]$connection.OwningProcess)) { throw 'CDP listener is outside the owned job' }`,
  ].join("; ");
  const result = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-NonInteractive", "-Command", script],
    { encoding: "utf8", timeout: 10_000, windowsHide: true },
  );
  assert.equal(
    result.status,
    0,
    `runtime CDP listener ownership failed: ${(result.stderr || result.stdout || "").trim()}`,
  );
}

async function connectLinuxWebDriver(endpoint, pageErrors) {
  const session = await webdriverRequest(endpoint, "POST", "/session", {
    capabilities: {},
  });
  const sessionId = session?.sessionId;
  assert.match(sessionId ?? "", /^[0-9a-f-]{36}$/iu, "WebDriver returned invalid session id");
  await webdriverRequest(
    endpoint,
    "POST",
    `/session/${encodeURIComponent(sessionId)}/timeouts`,
    { script: WEBDRIVER_STARTUP_SCRIPT_TIMEOUT_MS },
  );
  let closed = false;
  let observedPageErrors = 0;
  let scriptTransportTimeoutMs = WEBDRIVER_STARTUP_SCRIPT_TIMEOUT_MS + 5_000;
  const execute = async (script, args = []) =>
    webdriverRequest(
      endpoint,
      "POST",
      `/session/${encodeURIComponent(sessionId)}/execute/sync`,
      { script, args },
      scriptTransportTimeoutMs,
    );
  const collectPageErrors = async () => {
    const count = await execute(
      "return Number(window.__hubRuntimeAutomationErrors || 0);",
    );
    assert.ok(Number.isSafeInteger(count) && count >= observedPageErrors);
    while (observedPageErrors < count) {
      pageErrors.push("webview runtime error");
      observedPageErrors += 1;
    }
  };
  const page = {
    async evaluate(fn, arg) {
      assert.equal(typeof fn, "function", "WebDriver page.evaluate requires a function");
      try {
        return await execute(`return (${fn.toString()}).apply(null, arguments);`, arguments.length > 1 ? [arg] : []);
      } finally {
        await collectPageErrors().catch(() => undefined);
      }
    },
    async waitForTimeout(timeoutMs) {
      assert.ok(
        Number.isSafeInteger(timeoutMs) && timeoutMs >= 0 && timeoutMs <= 5_000,
        "WebDriver page delay must be a bounded integer",
      );
      await delay(timeoutMs);
      await collectPageErrors();
    },
  };
  return {
    page,
    async setWorkflowScriptTimeout() {
      await webdriverRequest(
        endpoint,
        "POST",
        `/session/${encodeURIComponent(sessionId)}/timeouts`,
        { script: WEBDRIVER_SCRIPT_TIMEOUT_MS },
      );
      scriptTransportTimeoutMs = WEBDRIVER_SCRIPT_TIMEOUT_MS + 5_000;
    },
    async installPageErrorProbe() {
      await page.evaluate(() => {
        if (window.__hubRuntimeAutomationErrorProbeInstalled) return;
        window.__hubRuntimeAutomationErrorProbeInstalled = true;
        window.__hubRuntimeAutomationErrors = 0;
        const record = () => {
          window.__hubRuntimeAutomationErrors += 1;
        };
        window.addEventListener("error", record);
        window.addEventListener("unhandledrejection", record);
      });
    },
    async close() {
      if (closed) return;
      closed = true;
      await webdriverRequest(
        endpoint,
        "DELETE",
        `/session/${encodeURIComponent(sessionId)}`,
        undefined,
        10_000,
      );
    },
  };
}

async function webdriverRequest(endpoint, method, pathname, body = undefined, timeoutMs = 10_000) {
  assert.ok(Number.isSafeInteger(timeoutMs) && timeoutMs > 0 && timeoutMs <= 305_000);
  const response = await fetch(`${endpoint}${pathname}`, {
    method,
    headers: body === undefined ? undefined : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(timeoutMs),
  });
  const payload = await response.json().catch(() => null);
  if (payload === null || typeof payload !== "object") {
    throw new Error(`WebDriver ${method} ${pathname} failed with HTTP ${response.status}`);
  }
  if (!response.ok) {
    const webdriverError = payload.value?.error;
    if (typeof webdriverError === "string" && webdriverError.length > 0) {
      throw new Error(`WebDriver ${method} ${pathname} returned ${webdriverError}`);
    }
    throw new Error(`WebDriver ${method} ${pathname} failed with HTTP ${response.status}`);
  }
  return payload.value;
}

function findLoopbackListenerInode(port) {
  assert.ok(Number.isInteger(port) && port > 0 && port <= 65_535, "invalid loopback port");
  const encodedPort = port.toString(16).padStart(4, "0").toUpperCase();
  for (const table of ["/proc/net/tcp", "/proc/net/tcp6"]) {
    for (const line of readFileSync(table, "utf8").trim().split("\n").slice(1)) {
      const fields = line.trim().split(/\s+/u);
      const [address, localPort] = fields[1]?.split(":") ?? [];
      if (
        localPort === encodedPort &&
        fields[3] === "0A" &&
        (address === "0100007F" || address === "00000000000000000000000001000000")
      ) {
        assert.match(fields[9] ?? "", /^\d+$/u, "loopback listener inode is invalid");
        return fields[9];
      }
    }
  }
  assert.fail("runtime WebDriver listener ownership failed: loopback listener is missing");
}

async function terminateLinuxProcessGroup(child, label) {
  const groupPid = child.pid;
  const signalGroup = (signal) => {
    try {
      process.kill(-groupPid, signal);
      return true;
    } catch (error) {
      if (error?.code === "ESRCH") return false;
      throw error;
    }
  };
  const sentTerm = signalGroup("SIGTERM");
  if (sentTerm) {
    try {
      await waitFor(
        () => !linuxProcessGroupAlive(groupPid),
        5_000,
        `${label} process group did not exit after SIGTERM`,
      );
      await waitForExit(child, 5_000, `${label} process group supervisor did not exit`);
      return;
    } catch {
      signalGroup("SIGKILL");
    }
  }
  await waitFor(
    () => !linuxProcessGroupAlive(groupPid),
    5_000,
    `${label} process group did not exit`,
  );
  await waitForExit(child, 5_000, `${label} process group supervisor did not exit`);
}

function linuxProcessGroupAlive(groupPid) {
  for (const entry of readdirSync("/proc")) {
    if (!/^\d+$/u.test(entry)) continue;
    try {
      const stat = readFileSync(`/proc/${entry}/stat`, "utf8");
      const fields = stat.slice(stat.lastIndexOf(")") + 1).trim().split(/\s+/u);
      if (fields[0] !== "Z" && Number(fields[2]) === groupPid) return true;
    } catch (error) {
      if (error?.code !== "ENOENT") throw error;
    }
  }
  return false;
}

export function sanitizeMetadataCorrelationTrace(value, clientLabel) {
  assert.match(clientLabel, /^(?:A1|A2|B|C|D)$/u, "metadata client label is invalid");
  assertPlainObject(value, "metadata correlation trace");
  assertExactEvidenceKeys(
    value,
    ["capacity", "dropped", "highWater", "events"],
    [],
    "metadata correlation trace",
  );
  assert.equal(value.capacity, 128, "metadata correlation capacity changed");
  assert.match(value.dropped, /^(?:0|[1-9][0-9]{0,19})$/u, "metadata dropped is invalid");
  assert.match(value.highWater, /^(?:0|[1-9][0-9]{0,19})$/u, "metadata high-water is invalid");
  assert.ok(Array.isArray(value.events), "metadata events must be an array");
  assert.ok(value.events.length <= 128, "metadata events exceed capacity");
  let prior = 0n;
  const events = value.events.map((event, index) => {
    const location = `metadata correlation event ${index}`;
    assertPlainObject(event, location);
    assertExactEvidenceKeys(event, [...METADATA_CORRELATION_EVENT_KEYS], [], location);
    const sequence = BigInt(event.eventSequence);
    assert.ok(sequence > prior, `${location} sequence is not monotonic`);
    assert.ok(sequence <= BigInt(value.highWater), `${location} exceeds high-water`);
    prior = sequence;
    for (const key of METADATA_CORRELATION_EVENT_KEYS) {
      const item = event[key];
      if (key === "clientLabel") {
        assert.ok(
          item === null || item === clientLabel,
          `${location}.clientLabel must be collector-owned`,
        );
      } else if (item === null) {
        continue;
      } else if (METADATA_CORRELATION_DECIMAL_KEYS.has(key)) {
        assert.match(item, /^(?:0|[1-9][0-9]{0,19})$/u, `${location}.${key} is invalid`);
      } else if (METADATA_CORRELATION_PSEUDONYM_KEYS.has(key)) {
        assert.match(item, /^[0-9a-f]{16}$/u, `${location}.${key} is not a safe prefix`);
      } else if (METADATA_CORRELATION_BOOLEAN_KEYS.has(key)) {
        assert.equal(typeof item, "boolean", `${location}.${key} is not boolean`);
      } else if (METADATA_CORRELATION_NUMBER_KEYS.has(key)) {
        assert.ok(
          Number.isSafeInteger(item) && item >= 0 && item <= 4_294_967_295,
          `${location}.${key} is not bounded`,
        );
      } else {
        assert.match(item, /^[a-z0-9_]{1,64}$/u, `${location}.${key} label is invalid`);
      }
    }
    return { ...event, clientLabel };
  });
  return { capacity: 128, dropped: value.dropped, highWater: value.highWater, events };
}

export function sanitizeMetadataFailureCorrelation(value) {
  assertPlainObject(value, "metadata failure correlation");
  assertExactEvidenceKeys(
    value,
    ["targetRoomPseudonym", "owner", "member"],
    [],
    "metadata failure correlation",
  );
  assert.match(
    value.targetRoomPseudonym,
    /^[0-9a-f]{16}$/u,
    "metadata failure room pseudonym is invalid",
  );
  const targetRoomPseudonym = value.targetRoomPseudonym;
  const owner = sanitizeMetadataCorrelationTrace(value.owner, "A1");
  const member = sanitizeMetadataCorrelationTrace(value.member, "B");
  assertMetadataFailureTargetTrace(owner, targetRoomPseudonym, "A1");
  assertMetadataFailureTargetTrace(member, targetRoomPseudonym, "B");
  return {
    targetRoomPseudonym,
    owner,
    member,
  };
}

export function sanitizeParticipationCorrelationCapture(value) {
  assertPlainObject(value, "participation correlation capture");
  assertExactEvidenceKeys(value, [
    "schemaVersion", "intervalMs", "stopped", "drained", "readFailures", "timeouts",
    "closeFailures", "drainFailures", "targetRoomPseudonym", "owner", "member",
  ], [], "participation correlation capture");
  assert.equal(value.schemaVersion, 1);
  assert.ok(Number.isSafeInteger(value.intervalMs) && value.intervalMs >= 1 && value.intervalMs <= 60_000);
  for (const key of ["stopped", "drained"]) assert.equal(typeof value[key], "boolean");
  assert.ok(!value.drained || value.stopped);
  for (const key of ["readFailures", "timeouts", "closeFailures", "drainFailures"]) {
    assert.ok(Number.isSafeInteger(value[key]) && value[key] >= 0 && value[key] <= 0xffff_ffff);
  }
  if (value.targetRoomPseudonym !== null) assert.match(value.targetRoomPseudonym, /^[0-9a-f]{16}$/u);
  const project = (side, label) => {
    const entry = value[side];
    assertPlainObject(entry, "participation client capture");
    assertExactEvidenceKeys(entry, ["trace", "samples", "contextCount", "failureCount", "duplicateEvents", "cooldownEvents", "capacityDropped"], [], "participation client capture");
    for (const key of ["samples", "contextCount", "failureCount", "duplicateEvents", "cooldownEvents", "capacityDropped"]) {
      assert.ok(Number.isSafeInteger(entry[key]) && entry[key] >= 0 && entry[key] <= 0xffff_ffff);
    }
    assert.ok(entry.contextCount <= 64 && entry.failureCount <= 64);
    const trace = sanitizeMetadataCorrelationTrace(entry.trace, label);
    assert.equal(trace.events.length, entry.contextCount + entry.failureCount);
    for (const event of trace.events) {
      assert.notEqual(value.targetRoomPseudonym, null);
      assert.equal(event.roomPseudonym, value.targetRoomPseudonym);
    }
    return { ...entry, trace };
  };
  // trace.dropped is the source ring counter. Collector omissions are separate;
  // neither these counters nor sampled snapshots imply lossless capture.
  return { ...value, owner: project("owner", "A1"), member: project("member", "B") };
}

export function projectMetadataFailureCorrelationTrace(value, targetRoomPseudonym, clientLabel) {
  assert.match(
    targetRoomPseudonym,
    /^[0-9a-f]{16}$/u,
    "metadata failure room pseudonym is invalid",
  );
  const trace = sanitizeMetadataCorrelationTrace(value, clientLabel);
  const events = trace.events.filter((event) => event.roomPseudonym === targetRoomPseudonym);
  assert.ok(events.length > 0, `metadata failure ${clientLabel} trace has no target-room events`);
  return { ...trace, events };
}

function assertMetadataFailureTargetTrace(trace, targetRoomPseudonym, clientLabel) {
  assert.ok(trace.events.length > 0, `metadata failure ${clientLabel} trace has no target-room events`);
  for (const [index, event] of trace.events.entries()) {
    assert.equal(
      event.roomPseudonym,
      targetRoomPseudonym,
      `metadata failure ${clientLabel} event ${index} is not target-room bound`,
    );
  }
}

function assertMetadataCorrelationEvidence(value, location) {
  assert.deepEqual(
    sanitizeSettledMetadataEvidence(
      value,
      (trace, clientLabel) => sanitizeMetadataCorrelationTrace(trace, clientLabel),
    ),
    value,
    `${location} is not sanitized settled evidence`,
  );
}

function assertExecutionEvidence(value, location) {
  assertPlainObject(value, location);
  assertExactEvidenceKeys(
    value,
    [
      "sourceSha",
      "binarySha256",
      "harnessSha256",
      "runtimeHarnessSha256",
      "roomDetailCorrelationSha256",
      "terminalStopSha256",
      "canonicalBackendErrorSha256",
      "settledMetadataEvidenceSha256",
      "firstMessageCorrelationSha256",
      "firstMessageRustCorrelationSha256",
      "platform",
      "profile",
      "worktreeState",
      "manualRetryCount",
      "isolatedClients",
      "teardownStatus",
      "processLeak",
    ],
    [],
    location,
  );
  for (const key of [
    "sourceSha",
    "binarySha256",
    "harnessSha256",
    "runtimeHarnessSha256",
    "roomDetailCorrelationSha256",
    "terminalStopSha256",
    "canonicalBackendErrorSha256",
    "settledMetadataEvidenceSha256",
    "firstMessageCorrelationSha256",
    "firstMessageRustCorrelationSha256",
  ]) {
    assert.match(value[key], /^[0-9a-f]{40,64}$/u, `${location}.${key} invalid`);
  }
  assert.match(value.platform, /^(?:win32|linux|darwin)$/u, `${location}.platform invalid`);
  assert.match(value.profile, /^(?:debug|release)$/u, `${location}.profile invalid`);
  assert.match(value.worktreeState, /^(?:clean|dirty)$/u, `${location}.worktreeState invalid`);
  assert.equal(value.manualRetryCount, 0, `${location}.manualRetryCount invalid`);
  assert.equal(value.isolatedClients, true, `${location}.isolatedClients invalid`);
  assert.match(value.teardownStatus, /^(?:complete|failed)$/u, `${location}.teardownStatus invalid`);
  assert.equal(typeof value.processLeak, "boolean", `${location}.processLeak invalid`);
}

function assertPlainObject(value, location) {
  assert.ok(
    value !== null && typeof value === "object" && !Array.isArray(value) &&
      Object.getPrototypeOf(value) === Object.prototype,
    `${location} must be a plain object`,
  );
}

export async function writeSanitizedEvidence(file, evidence, { secretValues } = {}) {
  assert.ok(
    Array.isArray(secretValues) && secretValues.length > 0,
    "evidence secret registry is required",
  );
  const bytes = Buffer.from(`${JSON.stringify(evidence, null, 2)}\n`, "utf8");
  assert.ok(bytes.length <= MAX_EVIDENCE_BYTES, "runtime evidence exceeds byte limit");
  for (const secret of secretValues) {
    assert.equal(typeof secret, "string", "evidence secret probes must be strings");
    const needle = Buffer.from(secret, "utf8");
    assert.ok(needle.length > 0, "evidence secret probes must not be empty");
    assert.equal(bytes.includes(needle), false, "runtime evidence contains a secret probe");
  }
  validateEvidence(evidence, "evidence");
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

export async function removeRuntimeRoot(owner) {
  const state = getOwnerState(owner);
  if (state.phase === "cleanup_failed") {
    assert.notEqual(state.tombstone, null, "runtime cleanup retry lost its tombstone");
    await rm(state.tombstone, {
      recursive: true,
      force: true,
      maxRetries: 20,
      retryDelay: 100,
    });
    state.phase = "deleted";
    state.tombstone = null;
    return;
  }
  assert.equal(state.phase, "active", "runtime root is not active");
  assert.equal(state.pendingLaunches, 0, "runtime root has a pending launch");
  assert.equal(state.activeProcesses.size, 0, "runtime root still owns live processes");
  state.phase = "deleting";
  let renamed = false;
  try {
    const safeRoot = await assertOwnedRuntimeRoot(owner, "deleting");
    await assertNoReparsePoints(safeRoot);
    const tombstone = `${safeRoot}.deleting-${randomUUID()}`;
    await renameWithTransientRetry(safeRoot, tombstone);
    renamed = true;
    state.tombstone = tombstone;
    await rm(tombstone, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
    state.phase = "deleted";
    state.tombstone = null;
  } catch (error) {
    state.phase = renamed ? "cleanup_failed" : "active";
    throw error;
  }
}

async function renameWithTransientRetry(source, destination) {
  for (let attempt = 0; ; attempt += 1) {
    try {
      await rename(source, destination);
      return;
    } catch (error) {
      if (
        attempt >= 20 ||
        !["EACCES", "EBUSY", "EPERM"].includes(error?.code)
      ) {
        throw error;
      }
      await delay(100);
    }
  }
}

export async function assertBytesAbsentFromDirectory(directory, secret, {
  readFile: readCandidate = readFile,
  delay: wait = delay,
  maxReadRetries = SECRET_SCAN_MAX_READ_RETRIES,
} = {}) {
  const needle = Buffer.from(secret, "utf8");
  assert.ok(needle.length > 0, "secret probe must not be empty");
  const pending = [path.resolve(directory)];
  while (pending.length > 0) {
    const current = pending.pop();
    for (const entry of await readdir(current, { withFileTypes: true })) {
      const candidate = path.join(current, entry.name);
      if (entry.isDirectory()) {
        pending.push(candidate);
      } else if (entry.isFile()) {
        let bytes;
        for (let attempt = 0; ; attempt += 1) {
          try {
            bytes = await readCandidate(candidate);
            break;
          } catch (error) {
            if (error?.code === "ENOENT") break;
            if (!["EBUSY", "EPERM"].includes(error?.code)) throw error;
            if (attempt >= maxReadRetries) {
              throw new Error("secret scan read retry exhausted");
            }
            await wait(SECRET_SCAN_RETRY_DELAY_MS);
          }
        }
        if (bytes === undefined) continue;
        assert.equal(
          bytes.includes(needle),
          false,
          `secret probe leaked as plaintext in ${candidate}`,
        );
      }
    }
  }
}

export function assertSafeRuntimeRoot(root) {
  const resolved = path.resolve(root);
  const temp = path.resolve(os.tmpdir());
  assert.notEqual(resolved, temp, "runtime root cannot be the system temp root");
  assert.ok(
    resolved.startsWith(`${temp}${path.sep}`),
    "runtime root must be a dedicated child of the system temp directory",
  );
  assert.notEqual(path.parse(resolved).root, resolved, "runtime root cannot be a volume root");
  return resolved;
}

function getOwnerState(owner) {
  const state = runtimeOwners.get(owner);
  assert.ok(state !== undefined, "runtime owner was not created by this harness");
  return state;
}

function beginOwnerLaunch(owner) {
  const state = getOwnerState(owner);
  assert.equal(state.phase, "active", "runtime root is not accepting launches");
  state.pendingLaunches += 1;
  return state;
}

async function assertOwnedRuntimeRoot(owner, expectedPhase = "active") {
  assert.ok(owner !== null && typeof owner === "object", "runtime owner is required");
  assert.equal(getOwnerState(owner).phase, expectedPhase, `runtime root is not ${expectedPhase}`);
  assert.match(owner.token, /^[0-9a-f-]{36}$/u, "runtime owner token is invalid");
  const resolved = assertSafeRuntimeRoot(owner.path);
  const metadata = await lstat(resolved);
  assert.equal(metadata.isSymbolicLink(), false, "runtime root cannot be a symbolic link");
  const canonical = await realpath(resolved);
  assert.equal(normalizeWindowsPath(canonical), normalizeWindowsPath(resolved), "runtime root cannot be a junction");
  assert.equal(await readFile(path.join(resolved, RUNTIME_MARKER), "utf8"), owner.token, "runtime owner token mismatch");
  return resolved;
}

async function assertNoReparsePoints(root) {
  const pending = [root];
  while (pending.length > 0) {
    const current = pending.pop();
    for (const entry of await readdir(current, { withFileTypes: true })) {
      const candidate = path.join(current, entry.name);
      let metadata;
      try {
        metadata = await lstat(candidate);
      } catch (error) {
        if (error?.code === "ENOENT") continue;
        throw error;
      }
      assert.equal(metadata.isSymbolicLink(), false, `runtime root contains reparse link: ${entry.name}`);
      if (metadata.isDirectory()) pending.push(candidate);
    }
  }
}

function normalizeWindowsPath(value) {
  return path.resolve(value).toLocaleLowerCase("en-US");
}

function assertDistinctPaths(paths) {
  const normalized = paths.map(normalizeWindowsPath);
  assert.equal(new Set(normalized).size, normalized.length, "runtime paths must be distinct");
}

function assertExactEvidenceKeys(value, required, optional, location) {
  const allowed = new Set([...required, ...optional]);
  for (const key of Object.keys(value)) {
    assert.equal(allowed.has(key), true, `${location}.${key} is not approved`);
  }
  for (const key of required) {
    assert.equal(Object.hasOwn(value, key), true, `${location}.${key} is required`);
  }
}

function assertAccountSyncDiagnostic(value, location) {
  assert.ok(
    value !== null && typeof value === "object" && !Array.isArray(value)
      && Object.getPrototypeOf(value) === Object.prototype,
    `${location} must be a plain diagnostic object`,
  );
  assert.equal(typeof value.state, "string", `${location}.state is required`);
  if (value.state === "query_failed") {
    assertExactEvidenceKeys(value, ["state", "code"], [], location);
    assert.match(value.code, /^[a-z0-9_]{1,64}$/u, `${location}.code is not approved`);
    return;
  }
  if (value.state === "not_observed" || value.state === "invalid_shape") {
    assertExactEvidenceKeys(value, ["state"], [], location);
    return;
  }
  assert.equal(value.state, "observed", `${location}.state is not approved`);
  assertExactEvidenceKeys(
    value,
    ["state", "trigger", "routesConsidered", "succeeded", "deferred", "failed", "failureClasses"],
    ["lastCatalogFailure", "lastDeviceSyncFailure", "routes"],
    location,
  );
  assert.equal(ACCOUNT_SYNC_TRIGGERS.has(value.trigger), true, `${location}.trigger is not approved`);
  for (const key of ["routesConsidered", "succeeded", "deferred", "failed"]) {
    assert.ok(
      Number.isSafeInteger(value[key]) && value[key] >= 0 && value[key] <= 4_294_967_295,
      `${location}.${key} is not a u32 count`,
    );
  }
  assert.ok(
    value.failureClasses !== null && typeof value.failureClasses === "object"
      && !Array.isArray(value.failureClasses)
      && Object.getPrototypeOf(value.failureClasses) === Object.prototype,
    `${location}.failureClasses must be a plain diagnostic object`,
  );
  assertExactEvidenceKeys(
    value.failureClasses,
    ACCOUNT_SYNC_FAILURE_COUNTER_KEYS,
    [],
    `${location}.failureClasses`,
  );
  for (const key of ACCOUNT_SYNC_FAILURE_COUNTER_KEYS) {
    assert.ok(
      Number.isSafeInteger(value.failureClasses[key])
        && value.failureClasses[key] >= 0
        && value.failureClasses[key] <= 4_294_967_295,
      `${location}.failureClasses.${key} is not a u32 count`,
    );
  }
  for (const key of ["lastCatalogFailure", "lastDeviceSyncFailure"]) {
    if (Object.hasOwn(value, key)) {
      assert.match(value[key], /^[a-z0-9_]{1,64}$/u, `${location}.${key} is not approved`);
    }
  }
  if (!Object.hasOwn(value, "routes")) return;
  assert.ok(
    value.routes !== null && typeof value.routes === "object" && !Array.isArray(value.routes)
      && Object.getPrototypeOf(value.routes) === Object.prototype,
    `${location}.routes must be a plain diagnostic object`,
  );
  assertExactEvidenceKeys(value.routes, ROUTE_COUNTER_KEYS, [], `${location}.routes`);
  for (const key of ROUTE_COUNTER_KEYS) {
    assert.ok(
      Number.isSafeInteger(value.routes[key]) && value.routes[key] >= 0 && value.routes[key] <= 65_535,
      `${location}.routes.${key} is not a u16 count`,
    );
  }
}

function assertRoomLiveDiagnostic(value, location) {
  assert.ok(
    value !== null && typeof value === "object" && !Array.isArray(value)
      && Object.getPrototypeOf(value) === Object.prototype,
    `${location} must be a plain diagnostic object`,
  );
  assertExactEvidenceKeys(
    value,
    [...ROOM_LIVE_DIAGNOSTIC_COUNT_KEYS, "prewarmReady", "prewarmDirectoryFailure"],
    [],
    location,
  );
  assert.equal(typeof value.prewarmReady, "boolean", `${location}.prewarmReady is not a boolean`);
  assert.equal(
    value.prewarmDirectoryFailure === null ||
      ROOM_LIVE_DIRECTORY_FAILURES.has(value.prewarmDirectoryFailure),
    true,
    `${location}.prewarmDirectoryFailure is not approved`,
  );
  for (const key of ROOM_LIVE_DIAGNOSTIC_COUNT_KEYS) {
    assert.ok(
      Number.isSafeInteger(value[key]) && value[key] >= 0 && value[key] <= 4_294_967_295,
      `${location}.${key} is not a u32 count`,
    );
  }
}

function validateEvidence(value, location, diagnosticScope = null) {
  const key = location.split(".").at(-1);
  if (value === null) {
    assert.fail(`${location} null field is not approved`);
  }
  if (typeof value === "boolean") {
    assert.equal(
      diagnosticScope,
      null,
      `${location} scoped diagnostic boolean field is not approved`,
    );
    assert.match(key, ALLOWED_EVIDENCE_BOOLEAN_KEY, `${location} boolean field is not approved`);
    return;
  }
  if (typeof value === "number") {
    assert.ok(Number.isSafeInteger(value) && value >= 0, `${location} number is not bounded`);
    if (diagnosticScope === "headReannouncements") {
      assert.equal(key, "attempted", `${location} HEADS number is not approved`);
      assert.ok(value <= 4, `${location} HEADS fanout exceeds bound`);
      return;
    }
    if (diagnosticScope === "routes") {
      assert.equal(ROUTE_COUNTER_KEYS.has(key), true, `${location} route counter is not approved`);
      assert.ok(value <= 65_535, `${location} route counter exceeds u16 bound`);
      return;
    }
    if (diagnosticScope === "delivery") {
      if (DELIVERY_RETRY_COUNTER_KEYS.has(key)) {
        assert.ok(value <= 4_294_967_295, `${location} retry counter exceeds u32 bound`);
        return;
      }
      assert.equal(
        DELIVERY_RETRY_CODE_KEYS.has(key),
        true,
        `${location} retry number is not approved`,
      );
      assert.ok(
        value >= 1 && value <= 65_535,
        `${location} retry code is outside nonzero u16 bound`,
      );
      return;
    }
    if (diagnosticScope === "terminalGovernance") {
      if (TERMINAL_GOVERNANCE_U32_KEYS.has(key)) {
        assert.ok(value <= 4_294_967_295, `${location} retry counter exceeds u32 bound`);
        return;
      }
      if (TERMINAL_GOVERNANCE_DRIVER_CODE_KEYS.has(key)) {
        assert.ok(
          value >= 1 && value <= 65_535,
          `${location} driver failure code is outside nonzero u16 bound`,
        );
        return;
      }
      if (key === "runtimeFailureCode") {
        assert.ok(value >= 1 && value <= 7, `${location} runtime failure code is not approved`);
        return;
      }
      assert.equal(key, "peakConcurrency", `${location} terminal governance number is not approved`);
      assert.ok(value <= 65_535, `${location} peak concurrency exceeds u16 bound`);
      return;
    }
    assert.match(key, ALLOWED_EVIDENCE_NUMBER_KEY, `${location} number field is not approved`);
    if (key === "failureCode") {
      assert.ok(value <= 65_535, `${location} failure code exceeds u16 bound`);
    }
    return;
  }
  if (typeof value === "string") {
    assert.ok(
      Buffer.byteLength(value, "utf8") <= MAX_EVIDENCE_STRING_BYTES,
      `${location} string exceeds byte limit`,
    );
    if (key === "failureFamily" && diagnosticScope !== "friendPacketRejections") {
      assert.fail(`${location} failureFamily is outside FriendPacket rejection scope`);
    }
    if (diagnosticScope === "friendPacketRejections") {
      assert.equal(key, "failureFamily", `${location} FriendPacket field is not approved`);
      assert.equal(
        FRIEND_PACKET_FAILURE_FAMILIES.has(value),
        true,
        `${location} FriendPacket failure family is not approved`,
      );
      return;
    }
    if (diagnosticScope === "headReannouncements") {
      assert.equal(key, "outcome", `${location} HEADS string is not approved`);
      assert.equal(
        HEAD_REANNOUNCEMENT_OUTCOMES.has(value),
        true,
        `${location} HEADS outcome is not approved`,
      );
      return;
    }
    if (diagnosticScope === "delivery") {
      if (key === "trigger") {
        assert.equal(
          DELIVERY_RETRY_TRIGGERS.has(value),
          true,
          `${location} delivery trigger is not approved`,
        );
      } else if (DELIVERY_RETRY_LANE_KEYS.has(key)) {
        assert.equal(
          DELIVERY_RETRY_LANES.has(value),
          true,
          `${location} retry lane is not approved`,
        );
      } else if (DELIVERY_RETRY_STAGE_KEYS.has(key)) {
        assert.equal(
          DELIVERY_RETRY_STAGES.has(value),
          true,
          `${location} retry stage is not approved`,
        );
      } else {
        assert.equal(
          key,
          "representativeBackoffDeadline",
          `${location} delivery string is not approved`,
        );
        assert.equal(
          DELIVERY_RETRY_DEADLINES.has(value),
          true,
          `${location} retry deadline is not approved`,
        );
      }
      return;
    } else if (diagnosticScope === "terminalGovernance") {
      if (key === "trigger") {
        assert.equal(
          TERMINAL_GOVERNANCE_TRIGGERS.has(value),
          true,
          `${location} trigger is not approved`,
        );
      } else if (TERMINAL_GOVERNANCE_LANE_KEYS.has(key)) {
        assert.equal(
          TERMINAL_GOVERNANCE_LANES.has(value),
          true,
          `${location} terminal governance lane is not approved`,
        );
      } else if (key === "representativeBackoffDeadline") {
        assert.equal(
          TERMINAL_GOVERNANCE_DEADLINES.has(value),
          true,
          `${location} terminal governance deadline is not approved`,
        );
      } else if (key === "retainedFailureKind") {
        assert.equal(
          TERMINAL_GOVERNANCE_RETAINED_FAILURE_KINDS.has(value),
          true,
          `${location} retained failure kind is not approved`,
        );
      } else {
        assert.equal(
          TERMINAL_GOVERNANCE_STAGE_KEYS.has(key),
          true,
          `${location} terminal governance string is not approved`,
        );
        assert.equal(
          TERMINAL_GOVERNANCE_STAGES.has(value),
          true,
          `${location} failure stage is not approved`,
        );
      }
      return;
    } else {
      assert.match(key, ALLOWED_EVIDENCE_STRING_KEY, `${location} string field is not approved`);
    }
    assert.match(value, ALLOWED_EVIDENCE_STRING, `${location} string contains unapproved bytes`);
    const enumValues = EVIDENCE_ENUMS[key];
    if (enumValues !== undefined) {
      assert.equal(enumValues.has(value), true, `${location} value is not approved`);
    }
    const valuePattern = EVIDENCE_VALUE_PATTERNS[key];
    if (valuePattern !== undefined) {
      assert.match(value, valuePattern, `${location} value is not approved`);
    }
    return;
  }
  if (Array.isArray(value)) {
    assert.equal(Object.keys(value).length, value.length, `${location} sparse array is not approved`);
    if (diagnosticScope === "friendPacketRejections") {
      assert.ok(value.length <= 8, `${location} FriendPacket rejection list exceeds bound`);
    } else if (diagnosticScope === "headReannouncements") {
      assert.ok(value.length <= 16, `${location} HEADS outcome list exceeds bound`);
    } else if (diagnosticScope === "roomSync" || diagnosticScope === "siblingBootstrap") {
      assert.ok(value.length <= 8, `${location} sync diagnostic list exceeds bound`);
    }
    for (let index = 0; index < value.length; index += 1) {
      assert.equal(Object.hasOwn(value, index), true, `${location} sparse array is not approved`);
      validateEvidence(value[index], `${location}[${index}]`, diagnosticScope);
    }
    return;
  }
  assert.ok(
    typeof value === "object" && Object.getPrototypeOf(value) === Object.prototype,
    `${location} must contain plain JSON values`,
  );
  for (const [key, item] of Object.entries(value)) {
    if (location === "evidence" && key === "execution") {
      assertExecutionEvidence(item, `${location}.${key}`);
      continue;
    }
    if (location === "evidence" && key === "metadataCorrelation") {
      assertMetadataCorrelationEvidence(item, `${location}.${key}`);
      continue;
    }
    if (location === "evidence" && key === "metadataFailureCorrelation") {
      assert.deepEqual(
        sanitizeMetadataFailureCorrelation(item),
        item,
        `${location}.${key} is not sanitized`,
      );
      continue;
    }
    if (location === "evidence" && key === "participationCorrelationCapture") {
      assert.deepEqual(sanitizeParticipationCorrelationCapture(item), item);
      continue;
    }
    if (location === "evidence" && key === "governanceCorrelationCapture") {
      assert.ok(item !== null && Object.getPrototypeOf(item) === Object.prototype);
      assert.deepEqual(Object.keys(item).sort(), [
        "closeFailures", "drainFailures", "drained", "intervalMs", "readFailures", "schemaVersion", "stopped", "timeouts",
      ]);
      assert.equal(item.schemaVersion, 1);
      assert.equal(item.intervalMs, 500);
      for (const name of ["stopped", "drained"]) assert.equal(typeof item[name], "boolean");
      for (const name of ["readFailures", "timeouts", "closeFailures", "drainFailures"]) {
        assert.ok(Number.isInteger(item[name]) && item[name] >= 0 && item[name] <= 0xffff_ffff);
      }
      if (item.drained) {
        assert.equal(item.stopped, true);
        assert.equal(item.closeFailures + item.drainFailures, 0);
      }
      continue;
    }
    if (location === "evidence" && key === "firstMessageCorrelation") {
      assert.deepEqual(
        sanitizeFirstMessageCorrelationEvidence(item),
        item,
        `${location}.${key} is not sanitized`,
      );
      continue;
    }
    if (location === "evidence" && key === "roomDetailCorrelation") {
      assert.deepEqual(
        sanitizeRoomDetailCorrelationTrace(item),
        item,
        `${location}.${key} is not sanitized`,
      );
      continue;
    }
    if (location === "evidence" && key === "governanceSyncCorrelation") {
      assert.deepEqual(
        validateGovernanceSyncCorrelationEvidence(item),
        item,
        `${location}.${key} is not sanitized`,
      );
      continue;
    }
    if (location === "evidence" && key === "memberActionFailureEvidence") {
      assert.deepEqual(
        sanitizeMemberActionFailureEvidence(item),
        item,
        `${location}.${key} is not sanitized`,
      );
      continue;
    }
    if (key !== "clientId") {
      assert.doesNotMatch(key, FORBIDDEN_EVIDENCE_KEY, `${location}.${key} is forbidden`);
    }
    if (key === "friendPacketRejections") {
      assert.match(
        location,
        /^evidence\.failureDiagnostics\[\d+\]$/u,
        `${location}.${key} diagnostic container is not approved`,
      );
      assert.ok(
        Array.isArray(item),
        `${location}.${key} must be a diagnostic array`,
      );
    } else if (key === "headReannouncements") {
      assert.match(
        location,
        /^evidence\.failureDiagnostics\[\d+\]$/u,
        `${location}.${key} diagnostic container is not approved`,
      );
      assert.ok(Array.isArray(item), `${location}.${key} must be a diagnostic array`);
    } else if (key === "roomSync" || key === "siblingBootstrap") {
      assert.match(
        location,
        /^evidence\.failureDiagnostics\[\d+\]$/u,
        `${location}.${key} diagnostic container is not approved`,
      );
      assert.ok(Array.isArray(item), `${location}.${key} must be a diagnostic array`);
    } else if (key === "accountSync") {
      assert.match(
        location,
        /^evidence\.failureDiagnostics\[\d+\]$/u,
        `${location}.${key} diagnostic container is not approved`,
      );
      assert.equal(diagnosticScope, null, `${location}.${key} nested diagnostic container is not approved`);
      assertAccountSyncDiagnostic(item, `${location}.${key}`);
      continue;
    } else if (key === "roomLive") {
      assert.match(
        location,
        /^evidence\.failureDiagnostics\[\d+\]$/u,
        `${location}.${key} diagnostic container is not approved`,
      );
      assert.equal(diagnosticScope, null, `${location}.${key} nested diagnostic container is not approved`);
      assertRoomLiveDiagnostic(item, `${location}.${key}`);
      continue;
    } else if (key === "routes" || key === "delivery" || key === "terminalGovernance") {
      assert.match(
        location,
        /^evidence\.failureDiagnostics\[\d+\]$/u,
        `${location}.${key} diagnostic container is not approved`,
      );
      assert.ok(
        item !== null && typeof item === "object"
          && !Array.isArray(item)
          && Object.getPrototypeOf(item) === Object.prototype,
        `${location}.${key} must be a plain diagnostic object`,
      );
    }
    if (item !== null && typeof item === "object") {
      assert.equal(diagnosticScope, null, `${location}.${key} nested diagnostic container is not approved`);
      assert.match(key, ALLOWED_EVIDENCE_CONTAINER_KEY, `${location}.${key} container is not approved`);
    }
    validateEvidence(
      item,
      `${location}.${key}`,
      key === "routes" || key === "delivery" || key === "terminalGovernance"
        || key === "friendPacketRejections" || key === "headReannouncements"
        || key === "roomSync" || key === "siblingBootstrap"
        ? key
        : diagnosticScope,
    );
  }
  if (diagnosticScope === "friendPacketRejections") {
    assert.deepEqual(
      Object.keys(value),
      ["failureFamily"],
      `${location} FriendPacket rejection shape is invalid`,
    );
  } else if (diagnosticScope === "headReannouncements") {
    assert.deepEqual(
      Object.keys(value),
      ["outcome", "attempted"],
      `${location} HEADS outcome shape is invalid`,
    );
  } else if (diagnosticScope === "roomSync" || diagnosticScope === "siblingBootstrap") {
    const fields = Object.keys(value);
    assert.ok(fields.length > 0, `${location} sync diagnostic entry is empty`);
    assert.equal(
      fields.every((field) => SYNC_DIAGNOSTIC_FIELDS.has(field)),
      true,
      `${location} sync diagnostic shape is invalid`,
    );
    assert.equal(
      Object.hasOwn(value, "retryReason"),
      value.outcome === "retry_scheduled",
      `${location} retry reason does not match outcome`,
    );
  } else if (diagnosticScope === "terminalGovernance") {
    assert.equal(
      Object.hasOwn(value, "outgoingFailureStage"),
      Object.hasOwn(value, "outgoingFailureCode"),
      `${location} outgoing failure stage and code must be paired`,
    );
    assert.equal(
      Object.hasOwn(value, "acceptanceFailureStage"),
      Object.hasOwn(value, "acceptanceFailureCode"),
      `${location} acceptance failure stage and code must be paired`,
    );
    const backoffGroup = [
      "representativeBackoffLane",
      "representativeBackoffAttemptCount",
      "representativeBackoffDeadline",
    ];
    const backoffPresent = backoffGroup.filter((field) => Object.hasOwn(value, field)).length;
    assert.ok(
      backoffPresent === 0 || backoffPresent === backoffGroup.length,
      `${location} terminal governance backoff group is partial`,
    );
    assert.equal(
      value.backoffWaiting > 0,
      backoffPresent === backoffGroup.length,
      `${location} terminal governance backoff count and representative disagree`,
    );
    if (Object.hasOwn(value, "backoffWaiting")) {
      assert.ok(
        value.backoffWaiting <= value.deferred,
        `${location} terminal governance backoff waiting exceeds deferred`,
      );
    }
    const retainedKind = value.retainedFailureKind;
    const retainedLane = Object.hasOwn(value, "retainedFailureLane");
    const retainedStage = Object.hasOwn(value, "retainedFailureStage");
    const retainedCode = Object.hasOwn(value, "retainedFailureCode");
    if (retainedKind === undefined) {
      assert.equal(
        retainedLane || retainedStage || retainedCode,
        false,
        `${location} retained failure fields require kind`,
      );
    } else if (retainedKind === "driver") {
      assert.equal(
        retainedLane && retainedStage && retainedCode,
        true,
        `${location} retained driver shape is incomplete`,
      );
    } else if (retainedKind === "timed_out" || retainedKind === "task_failed") {
      assert.equal(
        retainedLane && !retainedStage && !retainedCode,
        true,
        `${location} retained lane failure shape is invalid`,
      );
    } else if (retainedKind === "runtime") {
      assert.equal(
        !retainedLane && !retainedStage && retainedCode,
        true,
        `${location} retained runtime failure shape is invalid`,
      );
      assert.ok(
        value.retainedFailureCode <= 7,
        `${location} retained runtime failure code is not approved`,
      );
    }
  } else if (diagnosticScope === "delivery") {
    for (const group of [
      [
        "representativeBackoffLane",
        "representativeBackoffAttemptCount",
        "representativeBackoffDeadline",
      ],
      ["representativeFailureLane", "representativeFailureStage", "representativeFailureCode"],
      ["retainedFailureLane", "retainedFailureStage", "retainedFailureCode"],
    ]) {
      const present = group.filter((field) => Object.hasOwn(value, field)).length;
      assert.ok(
        present === 0 || present === group.length,
        `${location} retry diagnostic group is partial`,
      );
    }
  }
}

async function reserveLoopbackPort() {
  let server;
  let port;
  do {
    server = net.createServer();
    await new Promise((resolve, reject) => {
      server.once("error", reject);
      server.listen(0, "127.0.0.1", resolve);
    });
    const address = server.address();
    assert.ok(address !== null && typeof address === "object");
    port = address.port;
    if (reservedCdpPorts.has(port)) {
      await new Promise((resolve, reject) =>
        server.close((error) => (error ? reject(error) : resolve())),
      );
    }
  } while (reservedCdpPorts.has(port));
  reservedCdpPorts.add(port);
  let released = false;
  return {
    port,
    async release() {
      if (released) return;
      released = true;
      await new Promise((resolve, reject) =>
        server.close((error) => (error ? reject(error) : resolve())),
      );
    },
  };
}

async function waitFor(predicate, timeoutMs, message) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(message);
}

async function readSupervisorReady(child, timeoutMs) {
  let stdout = "";
  let stderr = "";
  let childError = null;
  child.stdout.setEncoding("utf8");
  child.stderr.setEncoding("utf8");
  child.stdout.on("data", (chunk) => {
    stdout += chunk;
  });
  child.stderr.on("data", (chunk) => {
    if (stderr.length < 4_096) stderr += chunk;
  });
  child.once("error", (error) => {
    childError = error;
  });
  await waitFor(() => {
    if (childError !== null) throw childError;
    const newline = stdout.indexOf("\n");
    if (newline >= 0) return true;
    if (child.exitCode !== null) {
      throw new Error(`job supervisor exited before ready: ${stderr.trim()}`);
    }
    return false;
  }, timeoutMs, "job supervisor did not become ready");
  return JSON.parse(stdout.slice(0, stdout.indexOf("\n")).trim());
}

async function waitForExit(child, timeoutMs, message) {
  if (child.exitCode !== null || child.signalCode !== null) return;
  await Promise.race([
    new Promise((resolve) => child.once("exit", resolve)),
    new Promise((_, reject) => setTimeout(() => reject(new Error(message)), timeoutMs)),
  ]);
}
