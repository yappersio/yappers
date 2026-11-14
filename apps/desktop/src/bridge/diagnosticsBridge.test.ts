import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  getAccountSyncDiagnostic,
  getDesktopBuildProvenance,
  getNetworkDiagnostic,
} from "./diagnosticsBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

const SOURCE_SHA = "0123abcd" + "e".repeat(32);
const FRONTEND_SHA = "9f8e7d6c" + "a".repeat(56);

const PROVENANCE = {
  sourceSha: SOURCE_SHA,
  worktreeState: "clean",
  profile: "release",
  features: ["custom-protocol"],
  frontendDistSha256: FRONTEND_SHA,
};

const ROUTES = {
  deliveryRoutes: 3,
  directOnlyPeers: 1,
  unresolvedDeliveryPeers: 0,
  manifestRefreshRoutes: 2,
  unresolvedManifestDevices: 1,
  accountSyncRoutes: 1,
  unresolvedAccountSyncDevices: 0,
};

const EVENT = {
  eventSequence: 1,
  relativeMonotonicBucket: 4,
  desktopSessionOrdinal: 2,
  networkGeneration: 3,
  transitionId: 1,
  accountState: "ready",
  ownerBefore: "stopped",
  operation: "full_start",
  primaryOutcome: "completed",
  cleanupDisposition: "proven_clean",
  cleanupWriter: "guard_complete",
  childRuntime: null,
  joinOutcome: "not_applicable",
  callerCancelled: false,
  ownerAfter: "full",
  firstAmbiguous: false,
};

/** A delivery pass without a backoff or a failure to name: the backend leaves those keys out. */
const DELIVERY = {
  trigger: "interval",
  routesConsidered: 2,
  attempted: 2,
  delivered: 1,
  deferred: 1,
  unsupported: 0,
  mailboxAcknowledged: 0,
  mailboxFailed: 0,
  failedRoutes: 0,
  exactBackoffWaiting: 1,
};

const DELIVERY_WITH_FAILURES = {
  ...DELIVERY,
  representativeBackoffLane: "generic",
  representativeBackoffAttemptCount: 2,
  representativeBackoffDeadline: "within_2_minutes",
  representativeFailureLane: "generic",
  representativeFailureStage: "connect",
  representativeFailureCode: 31,
  retainedFailureLane: "generic",
  retainedFailureStage: "receipt_settlement",
  retainedFailureCode: 41,
};

function networkDiagnostic(overrides: Record<string, unknown> = {}) {
  return {
    routes: ROUTES,
    delivery: null,
    networkState: "ready",
    networkFailure: null,
    networkOwner: "full",
    lastRefreshFailure: null,
    lifecycle: { capacity: 32, dropped: 0, firstAmbiguous: null, events: [EVENT] },
    friendPacketRejections: [{ failureFamily: "sender_authority" }],
    attachmentTransfers: [TRANSFER],
    ...overrides,
  };
}

const TRANSFER = {
  bytes: 4_000_000,
  elapsedMs: 2_000,
  bytesPerSecond: 2_000_000,
  ranges: 16,
  holders: 1,
  transport: "relay",
  rttMs: 40,
  meanRangeMs: 125,
  retries: 1,
  stalls: 0,
  complete: true,
};

const SYNC_REPORT = {
  routesConsidered: 3,
  succeeded: 2,
  deferred: 1,
  failed: 0,
  documentsProcessed: 12,
  accountCoreAppliedChanges: 3,
  accountCoreSentBytes: 2048,
  accountCoreReceivedBytes: 4096,
  localStateFailures: 0,
  routeUnavailableFailures: 1,
  peerAuthorityFailures: 0,
  catalogFailures: 0,
  peerGovernanceFailures: 0,
  deviceSyncFailures: 2,
  manifestRefreshFailures: 0,
  runtimeTaskFailures: 0,
  attemptTimeoutFailures: 0,
  skippedContacts: 0,
  lastCatalogFailure: null,
  lastPeerGovernanceFailure: null,
  lastDeviceSyncFailure: "connect",
};

function syncDiagnostic(overrides: Record<string, unknown> = {}) {
  return {
    trigger: "startup",
    report: SYNC_REPORT,
    routes: ROUTES,
    deviceSync: [
      {
        occurredAtMs: 1_780_000_000_000,
        direction: "outbound",
        outcome: "completed",
        byteCount: 2048,
      },
    ],
    ...overrides,
  };
}

describe("getDesktopBuildProvenance", () => {
  it("reads the build the desktop reports", async () => {
    vi.mocked(invoke).mockResolvedValue(PROVENANCE);
    await expect(getDesktopBuildProvenance()).resolves.toEqual(PROVENANCE);
    expect(invoke).toHaveBeenCalledWith("get_desktop_build_provenance");
    vi.mocked(invoke).mockResolvedValue({ ...PROVENANCE, worktreeState: "dirty", features: [] });
    await expect(getDesktopBuildProvenance()).resolves.toMatchObject({
      worktreeState: "dirty",
      features: [],
    });
  });

  it.each([
    ["a commit that is not 40 lowercase hex characters", { sourceSha: SOURCE_SHA.toUpperCase() }],
    ["a short commit", { sourceSha: SOURCE_SHA.slice(0, 8) }],
    ["a frontend hash that is not 64 hex characters", { frontendDistSha256: FRONTEND_SHA.slice(1) }],
    ["an unknown worktree state", { worktreeState: "modified" }],
    ["a profile that is not a code", { profile: "release build" }],
    ["features that are not a list", { features: "custom-protocol" }],
    ["a feature that is not a code", { features: ["custom protocol"] }],
    ["a missing commit", { sourceSha: undefined }],
  ])("rejects %s", async (_, overrides) => {
    vi.mocked(invoke).mockResolvedValue({ ...PROVENANCE, ...overrides });
    await expect(getDesktopBuildProvenance()).rejects.toThrow();
  });

  it("drops a key it does not know, never handing it on", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...PROVENANCE, deviceSecret: "s3cr3t" });
    const build = await getDesktopBuildProvenance();
    expect(build).toEqual(PROVENANCE);
    expect(JSON.stringify(build)).not.toContain("s3cr3t");
  });
});

describe("getNetworkDiagnostic", () => {
  it("reads the diagnostic with its routes, lifecycle and rejections", async () => {
    vi.mocked(invoke).mockResolvedValue(networkDiagnostic());
    await expect(getNetworkDiagnostic()).resolves.toEqual({
      routes: ROUTES,
      delivery: null,
      networkState: "ready",
      networkFailure: null,
      networkOwner: "full",
      lastRefreshFailure: null,
      lifecycle: { capacity: 32, dropped: 0, firstAmbiguous: null, events: [EVENT] },
      friendPacketRejections: ["sender_authority"],
      attachmentTransfers: [TRANSFER],
    });
    expect(invoke).toHaveBeenCalledWith("get_network_diagnostic");
    vi.mocked(invoke).mockResolvedValue(networkDiagnostic({ attachmentTransfers: undefined }));
    await expect(getNetworkDiagnostic()).resolves.toMatchObject({ attachmentTransfers: [] });
  });

  it("reads a delivery pass whose backoff and failure keys the backend left out as none", async () => {
    vi.mocked(invoke).mockResolvedValue(networkDiagnostic({ delivery: DELIVERY }));
    const quiet = await getNetworkDiagnostic();
    expect(quiet.delivery).toMatchObject({ trigger: "interval", delivered: 1, exactBackoffWaiting: 1 });
    expect(quiet.delivery).toMatchObject({
      representativeBackoffLane: null,
      representativeBackoffAttemptCount: null,
      representativeFailureCode: null,
      retainedFailureStage: null,
    });
    vi.mocked(invoke).mockResolvedValue(networkDiagnostic({ delivery: DELIVERY_WITH_FAILURES }));
    const failing = await getNetworkDiagnostic();
    expect(failing.delivery).toMatchObject({
      representativeBackoffLane: "generic",
      representativeBackoffAttemptCount: 2,
      representativeBackoffDeadline: "within_2_minutes",
      representativeFailureStage: "connect",
      representativeFailureCode: 31,
      retainedFailureStage: "receipt_settlement",
      retainedFailureCode: 41,
    });
  });

  it("reads a network that is down, with no routes, no delivery and a failure", async () => {
    vi.mocked(invoke).mockResolvedValue(
      networkDiagnostic({
        routes: null,
        networkState: "error",
        networkFailure: "runtime_unavailable",
        networkOwner: "stopped",
        lastRefreshFailure: "route_refresh",
        lifecycle: { capacity: 32, dropped: 5, firstAmbiguous: EVENT, events: [] },
        friendPacketRejections: [],
      }),
    );
    await expect(getNetworkDiagnostic()).resolves.toMatchObject({
      routes: null,
      networkState: "error",
      networkFailure: "runtime_unavailable",
      lastRefreshFailure: "route_refresh",
      lifecycle: { dropped: 5, firstAmbiguous: EVENT, events: [] },
      friendPacketRejections: [],
    });
  });

  it.each([
    ["a route count below zero", { routes: { ...ROUTES, deliveryRoutes: -1 } }],
    ["a route count past 16 bits", { routes: { ...ROUTES, deliveryRoutes: 65_536 } }],
    ["a missing route count", { routes: { ...ROUTES, accountSyncRoutes: undefined } }],
    ["a state that is not a code", { networkState: "not ready" }],
    ["a failure that is not a string", { networkFailure: 3 }],
    ["a missing lifecycle", { lifecycle: undefined }],
    ["lifecycle events that are not a list", { lifecycle: { capacity: 32, dropped: 0, firstAmbiguous: null, events: {} } }],
    [
      "an event with a non-boolean flag",
      { lifecycle: { capacity: 32, dropped: 0, firstAmbiguous: null, events: [{ ...EVENT, callerCancelled: "no" }] } },
    ],
    ["a delivery pass with a non-numeric count", { delivery: { ...DELIVERY, delivered: "1" } }],
    ["a rejection without its family", { friendPacketRejections: [{}] }],
    ["a transfer without its byte count", { attachmentTransfers: [{ ...TRANSFER, bytes: undefined }] }],
    ["a transfer whose transport is not a code", { attachmentTransfers: [{ ...TRANSFER, transport: "via relay" }] }],
  ])("rejects %s", async (_, overrides) => {
    vi.mocked(invoke).mockResolvedValue(networkDiagnostic(overrides));
    await expect(getNetworkDiagnostic()).rejects.toThrow();
  });

  it("reads only the fields it knows, so a field a newer backend adds neither breaks it nor leaks", async () => {
    vi.mocked(invoke).mockResolvedValue(
      networkDiagnostic({
        relayUrl: "https://user:pass@relay.example.org/?token=abc",
        routes: { ...ROUTES, peerAddress: "10.0.0.7:4433" },
        lifecycle: { capacity: 32, dropped: 0, firstAmbiguous: null, events: [{ ...EVENT, endpointId: "ff".repeat(32) }] },
      }),
    );
    const diagnostic = await getNetworkDiagnostic();
    expect(diagnostic.routes).toEqual(ROUTES);
    expect(diagnostic.lifecycle.events).toEqual([EVENT]);
    const text = JSON.stringify(diagnostic);
    for (const leaked of ["relay.example.org", "10.0.0.7", "ffffffff", "token"]) {
      expect(text).not.toContain(leaked);
    }
  });
});

describe("getAccountSyncDiagnostic", () => {
  it("reads the last account sync pass with its routes and device sync records", async () => {
    vi.mocked(invoke).mockResolvedValue(syncDiagnostic());
    await expect(getAccountSyncDiagnostic()).resolves.toEqual({
      trigger: "startup",
      report: { ...SYNC_REPORT, skippedContacts: 0, lastPeerGovernanceFailure: null },
      routes: ROUTES,
      deviceSync: [
        {
          occurredAtMs: 1_780_000_000_000,
          direction: "outbound",
          outcome: "completed",
          byteCount: 2048,
        },
      ],
    });
    expect(invoke).toHaveBeenCalledWith("get_account_sync_diagnostic");
  });

  it("reads none before any pass ran, and a pass without routes or records", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await expect(getAccountSyncDiagnostic()).resolves.toBeNull();
    vi.mocked(invoke).mockResolvedValue(
      syncDiagnostic({
        routes: null,
        deviceSync: [
          { occurredAtMs: 5, direction: "inbound", outcome: "timed_out", byteCount: 0 },
        ],
      }),
    );
    await expect(getAccountSyncDiagnostic()).resolves.toMatchObject({
      routes: null,
      deviceSync: [{ outcome: "timed_out" }],
    });
  });

  it("reads the skipped contacts and the last peer governance failure", async () => {
    vi.mocked(invoke).mockResolvedValue(syncDiagnostic({}));
    await expect(getAccountSyncDiagnostic()).resolves.toMatchObject({
      report: { skippedContacts: 0, lastPeerGovernanceFailure: null },
    });
    vi.mocked(invoke).mockResolvedValue(
      syncDiagnostic({
        report: { ...SYNC_REPORT, skippedContacts: 3, lastPeerGovernanceFailure: "authority_mismatch" },
      }),
    );
    await expect(getAccountSyncDiagnostic()).resolves.toMatchObject({
      report: { skippedContacts: 3, lastPeerGovernanceFailure: "authority_mismatch" },
    });
  });

  it.each([
    ["a missing report", { report: undefined }],
    ["a report counter below zero", { report: { ...SYNC_REPORT, failed: -1 } }],
    ["a report counter past 32 bits", { report: { ...SYNC_REPORT, succeeded: 4_294_967_296 } }],
    ["a last failure that is not a code", { report: { ...SYNC_REPORT, lastCatalogFailure: "a b" } }],
    ["a skipped count below zero", { report: { ...SYNC_REPORT, skippedContacts: -1 } }],
    ["a missing skipped count", { report: { ...SYNC_REPORT, skippedContacts: undefined } }],
    ["a trigger that is not a string", { trigger: 1 }],
    ["records that are not a list", { deviceSync: null }],
    [
      "a record with a fractional byte count",
      { deviceSync: [{ occurredAtMs: 5, direction: "inbound", outcome: "accepted", byteCount: 1.5 }] },
    ],
  ])("rejects %s", async (_, overrides) => {
    vi.mocked(invoke).mockResolvedValue(syncDiagnostic(overrides));
    await expect(getAccountSyncDiagnostic()).rejects.toThrow();
  });

  it("passes a command refusal through untouched", async () => {
    const refusal = { code: "store_unavailable", entry: null };
    vi.mocked(invoke).mockRejectedValue(refusal);
    await expect(getAccountSyncDiagnostic()).rejects.toEqual(refusal);
  });
});
