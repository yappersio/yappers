// Settings > About's diagnostics (X1): what one reading gathers, how the relay
// and the live paths reduce to the facts the page shows, and the plain-text
// report "Copy diagnostics" puts on the clipboard.
//
// Redaction. The report is built from typed fields only, never from a
// response's own text, so a key the backend adds later cannot reach it. Ids
// are cut to their first `ID_CHARS` characters (the commit and the frontend
// hash, and the Space and peer ids of the live paths), a relay is named by its
// host alone (no user info, path or query), every backend code is cleaned to
// `[A-Za-z0-9_.:-]`, and no name, message or key is ever read: the only Space
// data used is its id and what presence says of its members' paths. The report
// is English whatever the interface language: it is for whoever reads a bug
// report.

import { BUILD_VERSION } from "../../app/shell/buildInfo";
import { getAppHealth, type AppHealth } from "../../bridge/appHealthBridge";
import { commandErrorCode } from "../../bridge/backend";
import {
  getAccountSyncDiagnostic,
  getDesktopBuildProvenance,
  getNetworkDiagnostic,
  type AccountSyncDiagnostic,
  type AccountSyncReport,
  type DesktopBuildProvenance,
  type NetworkDiagnostic,
  type NetworkLifecycleEvent,
  type NetworkRouteDiagnostic,
} from "../../bridge/diagnosticsBridge";
import { getRelaySettings, type RelaySettings } from "../../bridge/relaySettingsBridge";
import {
  scopedSpacePresence,
  type ScopedPeerLinkPath,
  type ScopedSpacePresence,
} from "../../bridge/scopedPresenceBridge";

/** How many characters of an id the report shows. */
export const ID_CHARS = 8;

/** The most peers and lifecycle events the report lists. */
const REPORT_PEERS = 32;
const REPORT_EVENTS = 12;

/** One reading of one part: what it found, or the code it failed with. */
export type DiagnosticsPart<T> =
  | { kind: "ready"; value: T }
  | { kind: "unavailable"; errorCode: string };

/** One live path this device holds to a member of a Space. */
export interface PeerPath {
  spaceId: string;
  accountId: string;
  path: ScopedPeerLinkPath;
  rttMs: number | null;
}

/** The live paths across the Spaces read, one per Space and peer. */
export interface PathFacts {
  /** Spaces whose presence was read. */
  spaces: number;
  /** Spaces whose presence could not be read. */
  unread: number;
  direct: number;
  relayed: number;
  /** Live sessions whose path the backend could not tell. */
  unknown: number;
  peers: PeerPath[];
}

export interface DiagnosticsSnapshot {
  readAtMs: number;
  appVersion: string;
  build: DiagnosticsPart<DesktopBuildProvenance>;
  relay: DiagnosticsPart<RelaySettings>;
  network: DiagnosticsPart<NetworkDiagnostic>;
  sync: DiagnosticsPart<AccountSyncDiagnostic | null>;
  paths: PathFacts;
  /** R-STORE-8: the store's checks, the storage budget and the stopped network subsystems. */
  health: DiagnosticsPart<AppHealth>;
}

// -- Facts --

/** How the account endpoint stands with its relays, as far as the relay status says. */
export type RelayConnection = "connected" | "connecting" | "fell_back" | "off" | "not_reported";

export interface RelayFacts {
  choice: RelaySettings["choice"];
  connection: RelayConnection;
  /** The connected home relay's host, when the status names one. */
  home: string | null;
}

/** `host[:port]` of a relay URL; `null` when it does not parse, so a bad URL is never echoed. */
function hostOf(url: string): string | null {
  try {
    return new URL(url).host || null;
  } catch {
    return null;
  }
}

function relayConnection(settings: RelaySettings): RelayConnection {
  if (!settings.applies) return "off";
  switch (settings.status.kind) {
    case "off":
      return "off";
    case "default":
      return "not_reported";
    case "custom_connecting":
    case "space_connecting":
    case "fallback_connecting":
      return "connecting";
    case "custom":
    case "space":
      return "connected";
    case "fallen_back":
      return "fell_back";
  }
}

/**
 * What the relay status says (pure). The default relays report no home, so
 * their connection is "not reported" rather than a guess; a custom relay is
 * connected exactly when it is the home relay; after a fall-back the home is
 * the default relay in use, or the last one while none is.
 */
export function relayFacts(settings: RelaySettings): RelayFacts {
  const { home } = settings.status;
  return {
    choice: settings.choice,
    connection: relayConnection(settings),
    home: home === null ? null : hostOf(home),
  };
}

/** The live paths in `answers` (pure): each online member a Space's presence gives a link. */
export function pathFacts(
  answers: readonly { spaceId: string; presence: ScopedSpacePresence }[],
  unread: number,
): PathFacts {
  const facts: PathFacts = {
    spaces: answers.length,
    unread,
    direct: 0,
    relayed: 0,
    unknown: 0,
    peers: [],
  };
  for (const { spaceId, presence } of answers) {
    for (const member of presence.members) {
      if (member.link === null) continue;
      facts[member.link.path] += 1;
      facts.peers.push({
        spaceId,
        accountId: member.accountId,
        path: member.link.path,
        rttMs: member.link.rttMs,
      });
    }
  }
  return facts;
}

/** Routes with no address yet, over the three kinds the network holds. */
export function unresolvedRoutes(routes: NetworkRouteDiagnostic): number {
  return (
    routes.unresolvedDeliveryPeers +
    routes.unresolvedManifestDevices +
    routes.unresolvedAccountSyncDevices
  );
}

/** The failure counters of an account sync pass, by kind, in the report's words. */
function syncFailureKinds(report: AccountSyncReport): [string, number][] {
  return [
    ["local state", report.localStateFailures],
    ["route unavailable", report.routeUnavailableFailures],
    ["peer authority", report.peerAuthorityFailures],
    ["catalog", report.catalogFailures],
    ["peer governance", report.peerGovernanceFailures],
    ["device sync", report.deviceSyncFailures],
    ["manifest refresh", report.manifestRefreshFailures],
    ["runtime task", report.runtimeTaskFailures],
    ["attempt timeout", report.attemptTimeoutFailures],
  ];
}

/** Every failure the last account sync pass counted, all kinds together. */
export function syncFailureTotal(report: AccountSyncReport): number {
  return syncFailureKinds(report).reduce((total, [, count]) => total + count, 0);
}

// -- Reading --

/** The calls one reading makes; the defaults are the bridges', a test hands its own. */
export interface DiagnosticsReaders {
  provenance(): Promise<DesktopBuildProvenance>;
  relay(): Promise<RelaySettings>;
  network(): Promise<NetworkDiagnostic>;
  sync(): Promise<AccountSyncDiagnostic | null>;
  presence(spaceId: string): Promise<ScopedSpacePresence>;
  health(): Promise<AppHealth>;
}

export const DIAGNOSTICS_READERS: DiagnosticsReaders = {
  provenance: getDesktopBuildProvenance,
  relay: getRelaySettings,
  network: getNetworkDiagnostic,
  sync: getAccountSyncDiagnostic,
  presence: scopedSpacePresence,
  health: getAppHealth,
};

/**
 * How long one part may take before it is reported as not read. A command
 * that waits on a busy backend lock must not hold the page, or a copy, for
 * as long as the app misbehaves, which is when a report is wanted most.
 */
export const READ_TIMEOUT_MS = 8_000;

/** `read`'s answer, or a rejection with `read_timed_out` when it takes longer than `timeoutMs`. */
function withTimeout<T>(read: () => Promise<T>, timeoutMs: number): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const timer = setTimeout(() => reject({ code: "read_timed_out" }), timeoutMs);
    Promise.resolve()
      .then(read)
      .then(resolve, reject)
      .finally(() => clearTimeout(timer));
  });
}

async function readPart<T>(
  read: () => Promise<T>,
  timeoutMs: number,
): Promise<DiagnosticsPart<T>> {
  try {
    return { kind: "ready", value: await withTimeout(read, timeoutMs) };
  } catch (error) {
    return { kind: "unavailable", errorCode: commandErrorCode(error) };
  }
}

async function readPaths(
  spaceIds: readonly string[],
  readers: DiagnosticsReaders,
  timeoutMs: number,
): Promise<PathFacts> {
  const settled = await Promise.allSettled(
    spaceIds.map(async (spaceId) => ({
      spaceId,
      presence: await withTimeout(() => readers.presence(spaceId), timeoutMs),
    })),
  );
  const answers: { spaceId: string; presence: ScopedSpacePresence }[] = [];
  let unread = 0;
  for (const result of settled) {
    if (result.status === "fulfilled") answers.push(result.value);
    else unread += 1;
  }
  return pathFacts(answers, unread);
}

/**
 * One reading of every part, each failing on its own: a part that could not
 * be read, or took longer than `timeoutMs`, is `unavailable` with its error
 * code and the rest still answer. `spaceIds` are the Spaces whose live paths
 * are counted.
 */
export async function readDiagnostics(
  spaceIds: readonly string[],
  readers: DiagnosticsReaders = DIAGNOSTICS_READERS,
  now: () => number = Date.now,
  timeoutMs: number = READ_TIMEOUT_MS,
): Promise<DiagnosticsSnapshot> {
  const [build, relay, network, sync, paths, health] = await Promise.all([
    readPart(readers.provenance, timeoutMs),
    readPart(readers.relay, timeoutMs),
    readPart(readers.network, timeoutMs),
    readPart(readers.sync, timeoutMs),
    readPaths(spaceIds, readers, timeoutMs),
    readPart(readers.health, timeoutMs),
  ]);
  return { readAtMs: now(), appVersion: BUILD_VERSION, build, relay, network, sync, paths, health };
}

// -- The report --

/** The first `ID_CHARS` characters of an id. */
export function shortId(id: string): string {
  return id.slice(0, ID_CHARS);
}

/** A backend code or host as one plain word: anything outside `[A-Za-z0-9_.:-]` becomes `?`. */
function word(text: string): string {
  return text.slice(0, 96).replace(/[^A-Za-z0-9_.:-]/gu, "?");
}

function orNone(text: string | null): string {
  return text === null ? "none" : word(text);
}

function unavailable(errorCode: string): string {
  return `unavailable (${word(errorCode)})`;
}

function isoTime(ms: number): string {
  const valid = Number.isFinite(ms) && Math.abs(ms) <= 8.64e15;
  return valid ? new Date(ms).toISOString() : "unknown time";
}

function buildLines(snapshot: DiagnosticsSnapshot): string[] {
  const lines = ["App", `  version: ${word(snapshot.appVersion)}`];
  if (snapshot.build.kind === "unavailable") {
    lines.push(`  build: ${unavailable(snapshot.build.errorCode)}`);
    return lines;
  }
  const build = snapshot.build.value;
  const features = build.features.length === 0 ? "none" : build.features.map(word).join(", ");
  lines.push(
    `  build: ${shortId(build.sourceSha)}, ${build.worktreeState}, ${word(build.profile)}`,
    `  features: ${features}`,
    `  frontend: ${shortId(build.frontendDistSha256)}`,
  );
  return lines;
}

function routeLine(routes: NetworkRouteDiagnostic): string {
  return [
    `  routes: delivery ${routes.deliveryRoutes}`,
    `(${routes.directOnlyPeers} direct-only, ${routes.unresolvedDeliveryPeers} without address),`,
    `manifest refresh ${routes.manifestRefreshRoutes}`,
    `(${routes.unresolvedManifestDevices} without address),`,
    `account sync ${routes.accountSyncRoutes}`,
    `(${routes.unresolvedAccountSyncDevices} without address)`,
  ].join(" ");
}

function eventLine(event: NetworkLifecycleEvent): string {
  const head =
    `#${event.eventSequence} session ${event.desktopSessionOrdinal}` +
    ` generation ${event.networkGeneration} transition ${event.transitionId}` +
    ` ${word(event.operation)} ${word(event.primaryOutcome)}`;
  const details = [
    `owner ${word(event.ownerBefore)} -> ${word(event.ownerAfter)}`,
    `account ${word(event.accountState)}`,
    `cleanup ${word(event.cleanupDisposition)} by ${word(event.cleanupWriter)}`,
    `join ${word(event.joinOutcome)}`,
    event.childRuntime === null ? "" : `child ${word(event.childRuntime)}`,
    event.callerCancelled ? "caller cancelled" : "",
    event.firstAmbiguous ? "FIRST AMBIGUOUS" : "",
    `at bucket ${event.relativeMonotonicBucket}`,
  ];
  return [head, ...details.filter((detail) => detail !== "")].join(", ");
}

function deliveryLines(network: NetworkDiagnostic): string[] {
  const delivery = network.delivery;
  if (delivery === null) return ["  delivery: no retry pass yet"];
  const lines = [
    [
      `  delivery: ${word(delivery.trigger)},`,
      `${delivery.routesConsidered} considered, ${delivery.attempted} attempted,`,
      `${delivery.delivered} delivered, ${delivery.deferred} deferred,`,
      `${delivery.unsupported} unsupported,`,
      `mailbox ${delivery.mailboxAcknowledged} acknowledged ${delivery.mailboxFailed} failed,`,
      `${delivery.failedRoutes} failed routes, ${delivery.exactBackoffWaiting} waiting in backoff`,
    ].join(" "),
  ];
  if (delivery.representativeBackoffLane !== null) {
    lines.push(
      `    backoff: ${word(delivery.representativeBackoffLane)},` +
        ` attempt ${delivery.representativeBackoffAttemptCount ?? 0},` +
        ` deadline ${orNone(delivery.representativeBackoffDeadline)}`,
    );
  }
  if (delivery.representativeFailureLane !== null) {
    lines.push(
      `    failure: ${word(delivery.representativeFailureLane)},` +
        ` ${orNone(delivery.representativeFailureStage)},` +
        ` code ${delivery.representativeFailureCode ?? 0}`,
    );
  }
  if (delivery.retainedFailureLane !== null) {
    lines.push(
      `    retained failure: ${word(delivery.retainedFailureLane)},` +
        ` ${orNone(delivery.retainedFailureStage)},` +
        ` code ${delivery.retainedFailureCode ?? 0}`,
    );
  }
  return lines;
}

function relayLine(relay: DiagnosticsSnapshot["relay"]): string {
  if (relay.kind === "unavailable") return `  relays: ${unavailable(relay.errorCode)}`;
  const facts = relayFacts(relay.value);
  const home = facts.home === null ? "not reported" : word(facts.home);
  const connection = facts.connection.replace(/_/gu, " ");
  return `  relays: ${facts.choice}, home ${home}, connection ${connection}`;
}

function pathLines(paths: PathFacts): string[] {
  const lines = [
    `  live paths: ${paths.direct} direct, ${paths.relayed} relayed, ${paths.unknown} unknown` +
      ` (one per Space and peer; ${paths.spaces} Spaces read, ${paths.unread} unread)`,
  ];
  for (const peer of paths.peers.slice(0, REPORT_PEERS)) {
    const rtt = peer.rttMs === null ? "" : ` ${peer.rttMs} ms`;
    const space = shortId(peer.spaceId);
    lines.push(`    space ${space} peer ${shortId(peer.accountId)}: ${peer.path}${rtt}`);
  }
  if (paths.peers.length > REPORT_PEERS) {
    lines.push(`    and ${paths.peers.length - REPORT_PEERS} more`);
  }
  return lines;
}

function readyNetworkLines(network: NetworkDiagnostic): string[] {
  const rejections = network.friendPacketRejections;
  const trace = network.lifecycle;
  const lines = [
    network.routes === null ? "  routes: none yet" : routeLine(network.routes),
    ...deliveryLines(network),
    `  friend packet rejections: ${rejections.length}` +
      (rejections.length === 0 ? "" : ` (${rejections.map(word).join(", ")})`),
    `  lifecycle: ${trace.events.length} of ${trace.capacity} events kept,` +
      ` ${trace.dropped} dropped`,
  ];
  if (trace.firstAmbiguous !== null) {
    lines.push(`    first ambiguous: ${eventLine(trace.firstAmbiguous)}`);
  }
  for (const event of trace.events.slice(-REPORT_EVENTS)) lines.push(`    ${eventLine(event)}`);
  return lines;
}

function networkLines(snapshot: DiagnosticsSnapshot): string[] {
  const lines = ["Network"];
  const network = snapshot.network;
  if (network.kind === "unavailable") {
    lines.push(`  state: ${unavailable(network.errorCode)}`);
  } else {
    lines.push(
      `  state: ${word(network.value.networkState)}`,
      `  owner: ${word(network.value.networkOwner)}`,
      `  failure: ${orNone(network.value.networkFailure)}`,
      `  last refresh failure: ${orNone(network.value.lastRefreshFailure)}`,
    );
  }
  lines.push(relayLine(snapshot.relay), ...pathLines(snapshot.paths));
  if (network.kind === "ready") lines.push(...readyNetworkLines(network.value));
  return lines;
}

function failureBreakdown(report: AccountSyncReport): string {
  const named = syncFailureKinds(report)
    .filter(([, count]) => count > 0)
    .map(([kind, count]) => `${kind} ${count}`);
  return named.length === 0 ? "none" : `${syncFailureTotal(report)} (${named.join(", ")})`;
}

function syncLines(snapshot: DiagnosticsSnapshot): string[] {
  const lines = ["Sync"];
  if (snapshot.sync.kind === "unavailable") {
    lines.push(`  account sync: ${unavailable(snapshot.sync.errorCode)}`);
    return lines;
  }
  const sync = snapshot.sync.value;
  if (sync === null) {
    lines.push("  account sync: no pass yet");
    return lines;
  }
  const { report } = sync;
  lines.push(
    `  account sync: last pass ${word(sync.trigger)}`,
    `  routes: ${report.routesConsidered} considered, ${report.succeeded} succeeded,` +
      ` ${report.deferred} deferred, ${report.failed} failed`,
    `  documents: ${report.documentsProcessed} processed,` +
      ` ${report.accountCoreAppliedChanges} changes applied,` +
      ` ${report.accountCoreSentBytes} bytes sent,` +
      ` ${report.accountCoreReceivedBytes} bytes received`,
    `  failures: ${failureBreakdown(report)}`,
    ...(report.skippedContacts > 0 ? [`  contacts skipped: ${report.skippedContacts}`] : []),
    `  last catalog failure: ${orNone(report.lastCatalogFailure)}`,
    `  last peer governance failure: ${orNone(report.lastPeerGovernanceFailure)}`,
    `  last device sync failure: ${orNone(report.lastDeviceSyncFailure)}`,
    `  device sync records: ${sync.deviceSync.length}, newest first`,
  );
  for (const entry of sync.deviceSync) {
    const failure = entry.failureCode === null ? "" : `, failure code ${entry.failureCode}`;
    lines.push(
      `    ${isoTime(entry.occurredAtMs)} ${word(entry.direction)} ${word(entry.outcome)},` +
        ` ${entry.byteCount} bytes${failure}`,
    );
  }
  return lines;
}

/**
 * The app's health (R-STORE-8): each table a check found wrong, by name and
 * state, the storage budget, and each network subsystem the network runs
 * without, by code. The checks' own reasons and the subsystems' errors are
 * text, so they stay in the log, never in this report.
 */
function healthLines(snapshot: DiagnosticsSnapshot): string[] {
  const lines = ["Health"];
  if (snapshot.health.kind === "unavailable") {
    lines.push(`  health: ${unavailable(snapshot.health.errorCode)}`);
    return lines;
  }
  const { store, subsystems, attention } = snapshot.health.value;
  lines.push(`  attention: ${attention.length === 0 ? "none" : attention.join(", ")}`);
  if (store === null) {
    lines.push("  store: unreadable");
  } else {
    const { storage } = store;
    lines.push(
      `  store checks: ${store.deferredAuditsDone ? "finished" : "running"},` +
        ` ${store.tables.length} tables found wrong`,
      ...store.tables.map((table) => `    ${word(table.table)}: ${table.state}`),
      `  storage: ${storage.ownBytes} own, ${storage.cacheBytes} cache,` +
        ` ${storage.pendingBytes} pending of ${storage.budgetBytes} bytes` +
        (storage.full ? ", FULL" : ""),
    );
  }
  lines.push(`  subsystems down: ${subsystems.length === 0 ? "none" : subsystems.length}`);
  for (const subsystem of subsystems) {
    lines.push(`    ${word(subsystem.subsystem)}: ${subsystem.retrying ? "retrying" : "stopped"}`);
  }
  return lines;
}

/**
 * The plain-text report "Copy diagnostics" copies (pure): the build, the
 * network, the sync state and the app's health, redacted as described at the
 * top of this file.
 */
export function diagnosticsReport(snapshot: DiagnosticsSnapshot): string {
  return [
    "Yappers diagnostics",
    `Read at ${isoTime(snapshot.readAtMs)}`,
    "",
    ...buildLines(snapshot),
    "",
    ...networkLines(snapshot),
    "",
    ...syncLines(snapshot),
    "",
    ...healthLines(snapshot),
    "",
  ].join("\n");
}
