import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type {
  AccountSyncDiagnostic,
  DesktopBuildProvenance,
  NetworkDiagnostic,
} from "../../bridge/diagnosticsBridge";
import type { AppHealth } from "../../bridge/appHealthBridge";
import type { RelaySettings } from "../../bridge/relaySettingsBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import type { HubButtonState } from "../../shared/ui/primitive/HubButton";
import { diagnosticsReport, pathFacts, type DiagnosticsSnapshot } from "./diagnosticsModel";
import { DiagnosticsView } from "./SettingsDiagnostics";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SOURCE_SHA = "0123abcd" + "e".repeat(32);
const FRONTEND_SHA = "9f8e7d6c" + "a".repeat(56);
const SPACE = "3fa9c1d2" + "b".repeat(56);
const PEER = "9ab34c11" + "f".repeat(56);
const RELAY = "https://relay.example.org:8443/";

const ROUTES = {
  deliveryRoutes: 3,
  directOnlyPeers: 1,
  unresolvedDeliveryPeers: 0,
  manifestRefreshRoutes: 2,
  unresolvedManifestDevices: 1,
  accountSyncRoutes: 1,
  unresolvedAccountSyncDevices: 2,
};

const NETWORK: NetworkDiagnostic = {
  routes: ROUTES,
  delivery: null,
  networkState: "ready",
  networkFailure: null,
  networkOwner: "full",
  lastRefreshFailure: null,
  lifecycle: { capacity: 32, dropped: 0, firstAmbiguous: null, events: [] },
  friendPacketRejections: [],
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
  deviceSync: [],
};

const CUSTOM_RELAY: RelaySettings = {
  choice: "custom",
  urls: [RELAY],
  pkarr: null,
  status: { kind: "custom", home: RELAY, seq: 1 },
  applies: true,
};

const BUILD: DesktopBuildProvenance = {
  sourceSha: SOURCE_SHA,
  worktreeState: "clean",
  profile: "release",
  features: [],
  frontendDistSha256: FRONTEND_SHA,
};

const HEALTHY: AppHealth = {
  store: {
    tables: [],
    deferredAuditsDone: true,
    storage: { budgetBytes: 1000, ownBytes: 10, cacheBytes: 20, pendingBytes: 0, full: false },
  },
  subsystems: [],
  attention: [],
};

const SNAPSHOT: DiagnosticsSnapshot = {
  readAtMs: Date.UTC(2026, 8, 29, 12, 34, 56),
  appVersion: "0.1.0",
  build: { kind: "ready", value: BUILD },
  relay: { kind: "ready", value: CUSTOM_RELAY },
  network: { kind: "ready", value: NETWORK },
  sync: { kind: "ready", value: SYNC },
  paths: pathFacts(
    [
      {
        spaceId: SPACE,
        presence: {
          sharing: true,
          members: [
            { accountId: PEER, online: true, lastSeenMs: null, link: { path: "direct", rttMs: 289 } },
          ],
        },
      },
    ],
    0,
  ),
  health: { kind: "ready", value: HEALTHY },
};

function render({
  snapshot = SNAPSHOT,
  reading = false,
  copyState = "idle",
  saveState = "idle",
  locale = "en",
}: {
  snapshot?: DiagnosticsSnapshot | null;
  reading?: boolean;
  copyState?: HubButtonState;
  saveState?: HubButtonState;
  locale?: "en" | "tr";
} = {}) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <DiagnosticsView
        snapshot={snapshot}
        reading={reading}
        copyState={copyState}
        saveState={saveState}
        onRefresh={() => {}}
        onCopy={() => {}}
        onSaveLogs={() => {}}
      />
    </I18nProvider>,
  );
}

/** The value in the row labelled `label`. */
function rowValue(html: string, label: string): string {
  const labelAt = html.indexOf(`>${label}</span>`);
  expect(labelAt, `no row labelled ${label}`).toBeGreaterThanOrEqual(0);
  const control = html.indexOf('data-part="row-control"', labelAt);
  const value = html.slice(control, html.indexOf("</span>", control));
  return value.slice(value.lastIndexOf(">") + 1);
}

describe("DiagnosticsView", () => {
  it.each(["en", "tr"] as const)("keeps service codes in the report only (%s)", locale => {
    const snapshot: DiagnosticsSnapshot = { ...SNAPSHOT,
      network: { kind: "ready", value: { ...NETWORK, networkFailure: "runtime_unavailable" } },
      health: { kind: "ready", value: {
      ...HEALTHY, subsystems: [
        { subsystem: "mailbox_poll", error: "network_unavailable", retrying: false },
        { subsystem: "future_service", error: "unknown_failure", retrying: false },
      ],
    } } };
    const html = render({ locale, snapshot });
    expect(html).toContain(locale === "en" ? "Message checks" : "Mesaj kontrol\u00fc");
    expect(html).toContain(locale === "en" ? "Background service" : "Arka plan hizmeti");
    expect(html).not.toContain("mailbox_poll");
    expect(html).not.toContain("network_unavailable");
    const report = diagnosticsReport(snapshot);
    expect(report).toContain("mailbox_poll");
    expect(html).not.toContain("runtime_unavailable");
    expect(report).toContain("runtime_unavailable");
  });
  it("offers Copy diagnostics and a refresh from the first render, and shows a loading line until the first reading", () => {
    const html = render({ snapshot: null });
    expect(html).toContain("Copy diagnostics");
    expect(html).toContain('aria-label="Refresh diagnostics"');
    expect(html).toContain("Reading diagnostics...");
    expect(html).not.toContain("This build");
    expect(html).not.toContain("Live paths");
  });

  it("shows the build, the relays and paths, and the sync state of a reading", () => {
    const html = render();
    expect(html).not.toContain("Reading diagnostics");
    expect(rowValue(html, "Version")).toBe("0.1.0");
    expect(rowValue(html, "Build")).toBe("0123abcd \u00b7 release");
    expect(rowValue(html, "Frontend")).toBe("9f8e7d6c");
    expect(rowValue(html, "Relays")).toBe("Your own relays");
    expect(rowValue(html, "Home relay")).toBe("relay.example.org:8443");
    expect(rowValue(html, "Relay connection")).toBe("Connected");
    expect(rowValue(html, "Live paths")).toBe("1 direct, 0 relayed");
    expect(html).toContain("Counted per Space and person, over 1 Space.");
    expect(rowValue(html, "Routes without an address")).toBe("3");
    expect(html).not.toContain("Network problem");
    expect(rowValue(html, "Last account sync")).toBe("At startup");
    expect(rowValue(html, "Devices reached")).toBe("2 of 3 succeeded, 1 deferred, 0 failed");
    expect(rowValue(html, "Documents processed")).toBe("12");
    expect(rowValue(html, "Failures")).toBe("3");
    expect(rowValue(html, "Last device sync failure")).toBe("Sync failed");
  });

  it("shows the latest Space file transfers as a compact table", () => {
    const snapshot: DiagnosticsSnapshot = {
      ...SNAPSHOT,
      network: { kind: "ready", value: { ...NETWORK, attachmentTransfers: [
        { bytes: 2_048, elapsedMs: 450, bytesPerSecond: 4_551, ranges: 3, holders: 2,
          transport: "direct", rttMs: 120, meanRangeMs: 150, retries: 0, stalls: 0,
          complete: true },
        { bytes: 1_048_576, elapsedMs: 8_000, bytesPerSecond: 131_072, ranges: 9, holders: 1,
          transport: "relay", rttMs: null, meanRangeMs: 900, retries: 2, stalls: 1,
          complete: false },
      ] } },
    };
    const html = render({ snapshot });
    expect(html).toContain("File transfers");
    expect(html).toContain("Ranges");
    expect(html).toContain("Min RTT");
    expect(html).toContain("Direct");
    expect(html).toContain("Relay");
    expect(html).toContain("2 KB");
    expect(html).toContain("450 ms");
    expect(html).toContain("120 ms");
    const turkish = render({ snapshot, locale: "tr" });
    expect(turkish).toContain("Dosya aktarımları");
    expect(turkish).toContain("Doğrudan");
  });

  it("shows no id in full", () => {
    const html = render();
    for (const id of [SOURCE_SHA, FRONTEND_SHA, SPACE, PEER]) expect(html).not.toContain(id);
    expect(html).not.toMatch(/[0-9a-f]{9,}/u);
  });

  it("marks a build with local changes, and says the default relays report no home", () => {
    const defaultRelays: RelaySettings = {
      choice: "default",
      urls: [],
      pkarr: null,
      status: { kind: "default", home: null, seq: 1 },
      applies: true,
    };
    const html = render({
      snapshot: {
        ...SNAPSHOT,
        build: { kind: "ready", value: { ...BUILD, worktreeState: "dirty" } },
        relay: { kind: "ready", value: defaultRelays },
      },
    });
    expect(rowValue(html, "Build")).toBe("0123abcd \u00b7 release \u00b7 local changes");
    expect(rowValue(html, "Relays")).toBe("Default relays");
    expect(rowValue(html, "Home relay")).toBe("Not reported");
    expect(rowValue(html, "Relay connection")).toBe("Not reported");
  });

  it("names a network problem, and a failed count of live paths it could not read", () => {
    const html = render({
      snapshot: {
        ...SNAPSHOT,
        network: { kind: "ready", value: { ...NETWORK, networkFailure: "runtime_unavailable" } },
        paths: pathFacts([], 2),
      },
    });
    expect(rowValue(html, "Network problem")).toBe("Connection failed");
    expect(rowValue(html, "Live paths")).toBe("0 direct, 0 relayed");
    expect(html).toContain("over 0 Spaces; 2 couldn&#x27;t be read.");
  });

  it("says which part could not be read, and leaves the others", () => {
    const html = render({
      snapshot: {
        ...SNAPSHOT,
        build: { kind: "unavailable", errorCode: "backend_unavailable" },
        relay: { kind: "unavailable", errorCode: "relay_settings_unavailable" },
        network: { kind: "unavailable", errorCode: "store_unavailable" },
        sync: { kind: "unavailable", errorCode: "store_unavailable" },
      },
    });
    expect(html.match(/Couldn&#x27;t be read/gu)).toHaveLength(4);
    expect(html).not.toContain("backend_unavailable");
    expect(html).not.toContain("relay_settings_unavailable");
    expect(html.match(/Try refreshing/gu)).toHaveLength(4);
    expect(rowValue(html, "Version")).toBe("0.1.0");
    expect(rowValue(html, "Live paths")).toBe("1 direct, 0 relayed");
  });

  it("says account sync has not run yet", () => {
    const html = render({ snapshot: { ...SNAPSHOT, sync: { kind: "ready", value: null } } });
    expect(rowValue(html, "Last account sync")).toBe("Hasn&#x27;t run yet");
    expect(html).not.toContain("Documents processed");
    const quiet = render({
      snapshot: {
        ...SNAPSHOT,
        sync: {
          kind: "ready",
          value: {
            ...SYNC,
            report: { ...SYNC.report, routeUnavailableFailures: 0, deviceSyncFailures: 0, lastDeviceSyncFailure: null },
          },
        },
      },
    });
    expect(rowValue(quiet, "Failures")).toBe("None");
    expect(quiet).not.toContain("Last device sync failure");
  });

  it("shows the copy button's state, its failure, and a refresh that waits for the reading", () => {
    expect(render({ copyState: "busy" })).toMatch(/data-state="busy"/u);
    const failed = render({ copyState: "failed" });
    expect(failed).toContain("Couldn&#x27;t copy the diagnostics.");
    expect(failed).toContain('role="alert"');
    expect(render()).not.toContain("Couldn&#x27;t copy");
    expect(render({ reading: true })).toMatch(/aria-label="Refresh diagnostics"[^>]*aria-disabled="true"/u);
    expect(render()).not.toMatch(/aria-label="Refresh diagnostics"[^>]*aria-disabled/u);
  });

  it("offers Save logs beside the report, from the first render, and says what stays out of the file", () => {
    for (const html of [render({ snapshot: null }), render()]) {
      expect(byRole(html, "button", "Save logs")).not.toBeNull();
      expect(html).toContain("Recent logs in a file you choose.");
      expect(html).toContain("Secrets and messages are left out.");
    }
  });

  it("shows Save logs busy while the dialog is open, and only then", () => {
    expect(byRole(render({ saveState: "busy" }), "button", "Save logs")?.attrs["data-state"]).toBe("busy");
    expect(byRole(render(), "button", "Save logs")?.attrs["data-state"]).toBe("idle");
    // A busy save leaves Copy diagnostics alone.
    expect(byRole(render({ saveState: "busy" }), "button", "Copy diagnostics")?.attrs["data-state"]).toBe(
      "idle",
    );
  });

  it("is in Turkish too", () => {
    const html = render({ locale: "tr" });
    expect(byRole(html, "button", "G\u{fc}nl\u{fc}kleri kaydet")).not.toBeNull();
    expect(html).toContain("Son günlükler seçtiğin dosyaya");
    expect(html).toContain("Tan\u0131lama");
    expect(html).toContain("Tan\u0131lamay\u0131 kopyala");
    expect(html).toContain('aria-label="Tan\u0131lamay\u0131 yenile"');
    expect(html).toContain("Bu derleme");
    expect(rowValue(html, "S\u00fcr\u00fcm")).toBe("0.1.0");
    expect(rowValue(html, "Derleme")).toBe("0123abcd \u00b7 release");
    expect(rowValue(html, "Ana sunucu")).toBe("relay.example.org:8443");
    expect(rowValue(html, "Sunucu ba\u011flant\u0131s\u0131")).toBe("Ba\u011fl\u0131");
    expect(rowValue(html, "Canl\u0131 yollar")).toBe("1 doğrudan, 0 sunucu üzerinden");
    expect(rowValue(html, "Son hesap e\u015fitlemesi")).toBe("A\u00e7\u0131l\u0131\u015fta");
    expect(rowValue(html, "Ula\u015f\u0131lan cihazlar")).toBe("3 cihazdan 2 tanesi ba\u015far\u0131l\u0131, 1 ertelendi, 0 ba\u015far\u0131s\u0131z");
    const never = render({ locale: "tr", snapshot: { ...SNAPSHOT, sync: { kind: "ready", value: null } } });
    expect(rowValue(never, "Son hesap e\u015fitlemesi")).toBe("Hen\u00fcz \u00e7al\u0131\u015fmad\u0131");
  });
});
