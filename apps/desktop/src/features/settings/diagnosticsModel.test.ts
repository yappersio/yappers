import { describe, expect, it, vi } from "vitest";
import { diagnosticsMessages as en } from "../../i18n/catalogs/en/diagnostics";
import { diagnosticsMessages as tr } from "../../i18n/catalogs/tr/diagnostics";

import type {
  AccountSyncDiagnostic,
  DesktopBuildProvenance,
  NetworkDiagnostic,
} from "../../bridge/diagnosticsBridge";
import type { AppHealth } from "../../bridge/appHealthBridge";
import type { RelaySettings } from "../../bridge/relaySettingsBridge";
import type { ScopedSpacePresence } from "../../bridge/scopedPresenceBridge";
import {
  diagnosticsReport,
  ID_CHARS,
  pathFacts,
  READ_TIMEOUT_MS,
  readDiagnostics,
  relayFacts,
  shortId,
  syncFailureTotal,
  unresolvedRoutes,
  type DiagnosticsReaders,
  type DiagnosticsSnapshot,
} from "./diagnosticsModel";

const SOURCE_SHA = "0123abcd" + "e".repeat(32);
const FRONTEND_SHA = "9f8e7d6c" + "a".repeat(56);
const SPACE_A = "3fa9c1d2" + "b".repeat(56);
const SPACE_B = "77aa11cc" + "d".repeat(56);
const PEER_A = "9ab34c11" + "f".repeat(56);
const PEER_B = "c0ffee00" + "9".repeat(56);
const RELAY = "https://relay.example.org:8443/";

const BUILD: DesktopBuildProvenance = {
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
  unresolvedAccountSyncDevices: 2,
};

const EVENT = {
  eventSequence: 12,
  relativeMonotonicBucket: 4,
  desktopSessionOrdinal: 2,
  networkGeneration: 3,
  transitionId: 7,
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

const NETWORK: NetworkDiagnostic = {
  routes: ROUTES,
  delivery: {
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
    representativeBackoffLane: "generic",
    representativeBackoffAttemptCount: 2,
    representativeBackoffDeadline: "within_2_minutes",
    representativeFailureLane: null,
    representativeFailureStage: null,
    representativeFailureCode: null,
    retainedFailureLane: "generic",
    retainedFailureStage: "receipt_settlement",
    retainedFailureCode: 41,
  },
  networkState: "ready",
  networkFailure: null,
  networkOwner: "full",
  lastRefreshFailure: "route_refresh",
  lifecycle: {
    capacity: 32,
    dropped: 0,
    firstAmbiguous: { ...EVENT, eventSequence: 3, firstAmbiguous: true },
    events: [EVENT, { ...EVENT, eventSequence: 13, childRuntime: "mailbox", callerCancelled: true }],
  },
  friendPacketRejections: ["sender_authority", "carrier"],
};

const SYNC: AccountSyncDiagnostic = {
  trigger: "startup",
  report: {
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
  },
  routes: ROUTES,
  deviceSync: [
    {
      occurredAtMs: Date.UTC(2026, 8, 29, 12, 34, 50),
      direction: "outbound",
      outcome: "completed",
      byteCount: 2048,
    },
    {
      occurredAtMs: Date.UTC(2026, 8, 29, 12, 30, 1),
      direction: "inbound",
      outcome: "timed_out",
      byteCount: 0,
    },
  ],
};

function relaySettings(
  status: RelaySettings["status"],
  overrides: Partial<RelaySettings> = {},
): RelaySettings {
  return {
    choice: status.kind === "default" || status.kind === "off" ? "default" : "custom",
    urls: status.kind === "default" || status.kind === "off" ? [] : [RELAY],
    pkarr: null,
    status,
    applies: true,
    ...overrides,
  };
}

const PRESENCE_A: ScopedSpacePresence = {
  sharing: true,
  members: [
    { accountId: PEER_A, online: true, lastSeenMs: null, link: { path: "direct", rttMs: 289 } },
    { accountId: PEER_B, online: true, lastSeenMs: null, link: { path: "relayed", rttMs: null } },
    { accountId: "1".repeat(64), online: true, lastSeenMs: null, link: null },
    { accountId: "2".repeat(64), online: false, lastSeenMs: 5, link: null },
  ],
};

const PRESENCE_B: ScopedSpacePresence = {
  sharing: true,
  members: [
    { accountId: PEER_A, online: true, lastSeenMs: null, link: { path: "unknown", rttMs: 12 } },
  ],
};

const READ_AT = Date.UTC(2026, 8, 29, 12, 34, 56);

const HEALTHY: AppHealth = {
  store: {
    tables: [],
    deferredAuditsDone: true,
    storage: { budgetBytes: 1000, ownBytes: 10, cacheBytes: 20, pendingBytes: 0, full: false },
  },
  subsystems: [],
  attention: [],
};

function snapshot(overrides: Partial<DiagnosticsSnapshot> = {}): DiagnosticsSnapshot {
  return {
    readAtMs: READ_AT,
    appVersion: "0.1.0",
    build: { kind: "ready", value: BUILD },
    relay: { kind: "ready", value: relaySettings({ kind: "custom", home: RELAY, seq: 4 }) },
    network: { kind: "ready", value: NETWORK },
    sync: { kind: "ready", value: SYNC },
    paths: pathFacts(
      [
        { spaceId: SPACE_A, presence: PRESENCE_A },
        { spaceId: SPACE_B, presence: PRESENCE_B },
      ],
      1,
    ),
    health: { kind: "ready", value: HEALTHY },
    ...overrides,
  };
}

describe("relayFacts", () => {
  it("names the home relay by its host and calls a custom relay connected only when it is the home", () => {
    expect(relayFacts(relaySettings({ kind: "custom", home: RELAY, seq: 1 }))).toEqual({
      choice: "custom",
      connection: "connected",
      home: "relay.example.org:8443",
    });
    expect(relayFacts(relaySettings({ kind: "custom_connecting", home: null, seq: 1 }))).toEqual({
      choice: "custom",
      connection: "connecting",
      home: null,
    });
    expect(relayFacts(relaySettings({ kind: "fallback_connecting", home: null, seq: 1 }))).toMatchObject({
      connection: "connecting",
    });
    expect(relayFacts(relaySettings({ kind: "fallen_back", home: "https://n0.example.net/", seq: 1 }))).toEqual({
      choice: "custom",
      connection: "fell_back",
      home: "n0.example.net",
    });
  });

  it("reports the default relays' connection as not reported, and off when no relays run", () => {
    expect(relayFacts(relaySettings({ kind: "default", home: null, seq: 1 }))).toEqual({
      choice: "default",
      connection: "not_reported",
      home: null,
    });
    expect(relayFacts(relaySettings({ kind: "off", home: null, seq: 1 }))).toMatchObject({
      connection: "off",
    });
    // The local-only network uses no relays whatever the status says.
    const local = relaySettings({ kind: "default", home: null, seq: 1 }, { applies: false });
    expect(relayFacts(local).connection).toBe("off");
  });

  it("never echoes user info, a path or a query, or a URL that does not parse", () => {
    const facts = relayFacts(
      relaySettings({ kind: "custom", home: "https://user:hunter2@relay.example.org/path?token=abc", seq: 1 }),
    );
    expect(facts.home).toBe("relay.example.org");
    expect(relayFacts(relaySettings({ kind: "custom", home: "not a url hunter2", seq: 1 })).home).toBeNull();
  });
});

describe("pathFacts", () => {
  it("counts each online member's live path per Space, and leaves out members without a session", () => {
    const facts = pathFacts(
      [
        { spaceId: SPACE_A, presence: PRESENCE_A },
        { spaceId: SPACE_B, presence: PRESENCE_B },
      ],
      2,
    );
    expect(facts).toMatchObject({ spaces: 2, unread: 2, direct: 1, relayed: 1, unknown: 1 });
    expect(facts.peers).toEqual([
      { spaceId: SPACE_A, accountId: PEER_A, path: "direct", rttMs: 289 },
      { spaceId: SPACE_A, accountId: PEER_B, path: "relayed", rttMs: null },
      { spaceId: SPACE_B, accountId: PEER_A, path: "unknown", rttMs: 12 },
    ]);
    expect(pathFacts([], 0)).toEqual({ spaces: 0, unread: 0, direct: 0, relayed: 0, unknown: 0, peers: [] });
  });
});

describe("the reported counters", () => {
  it("adds up the routes without an address, and every failure kind of a sync pass", () => {
    expect(unresolvedRoutes(ROUTES)).toBe(3);
    expect(syncFailureTotal(SYNC.report)).toBe(3);
    expect(syncFailureTotal({ ...SYNC.report, attemptTimeoutFailures: 4, catalogFailures: 1 })).toBe(8);
  });

  it("cuts an id to eight characters", () => {
    expect(ID_CHARS).toBe(8);
    expect(shortId(SPACE_A)).toBe("3fa9c1d2");
    expect(shortId("abc")).toBe("abc");
  });
});

describe("readDiagnostics", () => {
  function readers(overrides: Partial<DiagnosticsReaders> = {}): DiagnosticsReaders {
    return {
      provenance: async () => BUILD,
      relay: async () => relaySettings({ kind: "default", home: null, seq: 1 }),
      network: async () => NETWORK,
      sync: async () => SYNC,
      presence: async (spaceId) => (spaceId === SPACE_A ? PRESENCE_A : PRESENCE_B),
      health: async () => HEALTHY,
      ...overrides,
    };
  }

  it("reads every part, and the live paths of the Spaces it is given", async () => {
    const read = await readDiagnostics([SPACE_A, SPACE_B], readers(), () => READ_AT);
    expect(read).toMatchObject({
      readAtMs: READ_AT,
      appVersion: expect.stringMatching(/^\d+\.\d+\.\d+/u),
      build: { kind: "ready", value: BUILD },
      network: { kind: "ready", value: NETWORK },
      sync: { kind: "ready", value: SYNC },
      paths: { spaces: 2, unread: 0, direct: 1, relayed: 1, unknown: 1 },
    });
  });

  it("lets a part fail alone, with the code it failed with", async () => {
    const read = await readDiagnostics(
      [SPACE_A, SPACE_B],
      readers({
        provenance: async () => {
          throw new Error("no such command");
        },
        network: async () => {
          throw { code: "store_unavailable", entry: null };
        },
        presence: async (spaceId) => {
          if (spaceId === SPACE_B) throw { code: "scoped_not_member" };
          return PRESENCE_A;
        },
      }),
      () => READ_AT,
    );
    expect(read.build).toEqual({ kind: "unavailable", errorCode: "backend_unavailable" });
    expect(read.network).toEqual({ kind: "unavailable", errorCode: "store_unavailable" });
    expect(read.relay.kind).toBe("ready");
    expect(read.sync.kind).toBe("ready");
    expect(read.paths).toMatchObject({ spaces: 1, unread: 1, direct: 1, relayed: 1 });
  });

  it("gives up on a part that never answers after the timeout, and keeps the rest", async () => {
    vi.useFakeTimers();
    try {
      const never = () => new Promise<never>(() => {});
      const reading = readDiagnostics(
        [SPACE_A, SPACE_B],
        readers({
          network: never,
          presence: (spaceId) => (spaceId === SPACE_A ? Promise.resolve(PRESENCE_A) : never()),
        }),
        () => READ_AT,
      );
      await vi.advanceTimersByTimeAsync(READ_TIMEOUT_MS - 1);
      let settled = false;
      void reading.then(() => {
        settled = true;
      });
      await vi.advanceTimersByTimeAsync(0);
      expect(settled).toBe(false);
      await vi.advanceTimersByTimeAsync(1);
      const read = await reading;
      expect(read.network).toEqual({ kind: "unavailable", errorCode: "read_timed_out" });
      expect(read.build).toMatchObject({ kind: "ready" });
      expect(read.sync).toMatchObject({ kind: "ready" });
      expect(read.paths).toMatchObject({ spaces: 1, unread: 1, direct: 1, relayed: 1 });
      // Every timer is gone: a part that answered in time left none behind.
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("leaves no timer behind when every part answers", async () => {
    vi.useFakeTimers();
    try {
      await readDiagnostics([SPACE_A], readers(), () => READ_AT);
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("asks nothing of presence without a Space", async () => {
    let asked = 0;
    const read = await readDiagnostics(
      [],
      readers({
        presence: async () => {
          asked += 1;
          return PRESENCE_A;
        },
      }),
    );
    expect(asked).toBe(0);
    expect(read.paths).toEqual({ spaces: 0, unread: 0, direct: 0, relayed: 0, unknown: 0, peers: [] });
  });
});

describe("diagnosticsReport", () => {
  it("lists the build, the network and the sync state as plain text", () => {
    const report = diagnosticsReport(snapshot());
    expect(report.split("\n").slice(0, 4)).toEqual([
      "Yappers diagnostics",
      "Read at 2026-09-29T12:34:56.000Z",
      "",
      "App",
    ]);
    for (const line of [
      "  version: 0.1.0",
      "  build: 0123abcd, clean, release",
      "  features: custom-protocol",
      "  frontend: 9f8e7d6c",
      "  state: ready",
      "  owner: full",
      "  failure: none",
      "  last refresh failure: route_refresh",
      "  relays: custom, home relay.example.org:8443, connection connected",
      "  live paths: 1 direct, 1 relayed, 1 unknown (one per Space and peer; 2 Spaces read, 1 unread)",
      "    space 3fa9c1d2 peer 9ab34c11: direct 289 ms",
      "    space 3fa9c1d2 peer c0ffee00: relayed",
      "    space 77aa11cc peer 9ab34c11: unknown 12 ms",
      "  friend packet rejections: 2 (sender_authority, carrier)",
      "  lifecycle: 2 of 32 events kept, 0 dropped",
      "  account sync: last pass startup",
      "  routes: 3 considered, 2 succeeded, 1 deferred, 0 failed",
      "  failures: 3 (route unavailable 1, device sync 2)",
      "  last peer governance failure: none",
      "  last device sync failure: connect",
      "    2026-09-29T12:34:50.000Z outbound completed, 2048 bytes",
      "    2026-09-29T12:30:01.000Z inbound timed_out, 0 bytes",
    ]) {
      expect(report.split("\n")).toContain(line);
    }
    expect(report).not.toContain("contacts skipped");
    expect(report).toContain("routes: delivery 3 (1 direct-only, 0 without address)");
    expect(report).toContain("backoff: generic, attempt 2, deadline within_2_minutes");
    expect(report).toContain("retained failure: generic, receipt_settlement, code 41");
    expect(report).toContain("child mailbox, caller cancelled");
    expect(report).toContain("first ambiguous: #3 session 2");
    expect(report).toContain("FIRST AMBIGUOUS");
    expect(report.endsWith("\n")).toBe(true);
  });

  it("lists what the app's health needs attention for, by code, without the errors' text", () => {
    const report = diagnosticsReport(
      snapshot({
        health: {
          kind: "ready",
          value: {
            store: {
              tables: [
                { table: "peer_governance", state: "degraded", reason: "row 7 does not decode" },
                { table: "profile_cache", state: "repaired", reason: "dropped" },
              ],
              deferredAuditsDone: false,
              storage: { budgetBytes: 100, ownBytes: 120, cacheBytes: 0, pendingBytes: 5, full: true },
            },
            subsystems: [{ subsystem: "inbox_processing", error: "fatal: key", retrying: false }],
            attention: ["store_degraded", "storage_full", "subsystem_stopped"],
          },
        },
      }),
    );
    const lines = report.split("\n");
    for (const line of [
      "Health",
      "  attention: store_degraded, storage_full, subsystem_stopped",
      "  store checks: running, 2 tables found wrong",
      "    peer_governance: degraded",
      "    profile_cache: repaired",
      "  storage: 120 own, 0 cache, 5 pending of 100 bytes, FULL",
      "  subsystems down: 1",
      "    inbox_processing: stopped",
    ]) {
      expect(lines).toContain(line);
    }
    expect(report).not.toContain("does not decode");
    expect(report).not.toContain("fatal: key");
    const unread = diagnosticsReport(
      snapshot({ health: { kind: "unavailable", errorCode: "read_timed_out" } }),
    );
    expect(unread.split("\n")).toContain("  health: unavailable (read_timed_out)");
  });

  it("says what could not be read, and what has not happened yet", () => {
    const report = diagnosticsReport(
      snapshot({
        build: { kind: "unavailable", errorCode: "backend_unavailable" },
        relay: { kind: "unavailable", errorCode: "relay_settings_unavailable" },
        network: { kind: "unavailable", errorCode: "store_unavailable" },
        sync: { kind: "ready", value: null },
        paths: pathFacts([], 0),
      }),
    );
    const lines = report.split("\n");
    expect(lines).toContain("  build: unavailable (backend_unavailable)");
    expect(lines).toContain("  relays: unavailable (relay_settings_unavailable)");
    expect(lines).toContain("  state: unavailable (store_unavailable)");
    expect(lines).toContain("  account sync: no pass yet");
    expect(report).not.toContain("friend packet rejections");
    const noRoutes = diagnosticsReport(
      snapshot({
        network: { kind: "ready", value: { ...NETWORK, routes: null, delivery: null, friendPacketRejections: [] } },
        sync: { kind: "unavailable", errorCode: "store_unavailable" },
      }),
    );
    expect(noRoutes.split("\n")).toContain("  routes: none yet");
    expect(noRoutes.split("\n")).toContain("  delivery: no retry pass yet");
    expect(noRoutes.split("\n")).toContain("  friend packet rejections: 0");
    expect(noRoutes.split("\n")).toContain("  account sync: unavailable (store_unavailable)");
  });

  describe("redaction", () => {
    /** Every id and hash the fixtures hold, in full. */
    const FULL_IDS = [SOURCE_SHA, FRONTEND_SHA, SPACE_A, SPACE_B, PEER_A, PEER_B];

    it("cuts every id to its first eight characters, leaving no longer run of hex", () => {
      const report = diagnosticsReport(snapshot());
      for (const id of FULL_IDS) {
        expect(report).not.toContain(id);
        expect(report).not.toContain(id.slice(0, ID_CHARS + 1));
        expect(report).toContain(id.slice(0, ID_CHARS));
      }
      expect(report).not.toMatch(/[0-9a-f]{9,}/u);
      // The unlisted peers of PRESENCE_A (no live session) are not in the report at all.
      expect(report).not.toContain("11111111");
      expect(report).not.toContain("22222222");
    });

    it("names a relay by its host alone", () => {
      const report = diagnosticsReport(
        snapshot({
          relay: {
            kind: "ready",
            value: relaySettings({
              kind: "custom",
              home: "https://user:hunter2@relay.example.org:8443/deep/path?token=zzz9#frag",
              seq: 1,
            }),
          },
        }),
      );
      expect(report).toContain("home relay.example.org:8443");
      for (const secret of ["hunter2", "user", "deep", "token", "zzz9", "frag", "https"]) {
        expect(report).not.toContain(secret);
      }
    });

    it("cleans a backend code to one plain word, so it cannot break a line or add one", () => {
      const hostile = "ready\nSecret: hunter2 \u{1F600}\ttoken=abc";
      const before = diagnosticsReport(snapshot()).split("\n").length;
      const report = diagnosticsReport(
        snapshot({
          network: {
            kind: "ready",
            value: {
              ...NETWORK,
              networkState: hostile,
              networkFailure: "a b/c",
              friendPacketRejections: [hostile],
            },
          },
          appVersion: "0.1.0\nInjected: yes",
        }),
      );
      expect(report).not.toContain("\t");
      expect(report).not.toContain("\u{1F600}");
      expect(report).not.toContain("\nSecret");
      expect(report).not.toContain("\nInjected");
      expect(report).toContain("  state: ready?Secret:?hunter2???token?abc");
      expect(report).toContain("  failure: a?b?c");
      expect(report).toContain("  version: 0.1.0?Injected:?yes");
      // One failure line and no lines gained; every line is printable ASCII, so it pastes anywhere.
      expect(report.split("\n")).toHaveLength(before);
      for (const line of report.split("\n")) expect(line).toMatch(/^[\x20-\x7e]*$/u);
    });

    it("lists at most 32 peers and 12 lifecycle events, saying how many more there are", () => {
      const crowded: ScopedSpacePresence = {
        sharing: true,
        members: Array.from({ length: 40 }, (_unused, index) => ({
          accountId: index.toString(16).padStart(64, "a"),
          online: true,
          lastSeenMs: null,
          link: { path: "direct" as const, rttMs: index },
        })),
      };
      const events = Array.from({ length: 20 }, (_unused, index) => ({ ...EVENT, eventSequence: index + 1 }));
      const report = diagnosticsReport(
        snapshot({
          paths: pathFacts([{ spaceId: SPACE_A, presence: crowded }], 0),
          network: {
            kind: "ready",
            value: { ...NETWORK, lifecycle: { capacity: 32, dropped: 0, firstAmbiguous: null, events } },
          },
        }),
      );
      const lines = report.split("\n");
      expect(lines.filter((line) => line.startsWith("    space "))).toHaveLength(32);
      expect(lines).toContain("    and 8 more");
      expect(lines.filter((line) => /^ {4}#\d+ session/u.test(line))).toHaveLength(12);
      expect(lines).toContain("  lifecycle: 20 of 32 events kept, 0 dropped");
      expect(lines.some((line) => line.startsWith("    #20 session"))).toBe(true);
      expect(lines.some((line) => line.startsWith("    #8 session"))).toBe(false);
    });
  });
});

describe("diagnostics labels", () => {
  it("names background services in both languages, without showing internal keys", () => {
    expect(en.services.mailbox_poll).toBe("Message checks");
    expect(tr.services.mailbox_poll).toBe("Mesaj kontrolü");
    expect(Object.keys(en.services)).toEqual(Object.keys(tr.services));
    for (const catalog of [en, tr]) {
      expect(catalog.syncTrigger("new_internal_trigger")).not.toContain("internal");
      for (const label of Object.values(catalog.services)) expect(label).not.toContain("_");
    }
  });
});
