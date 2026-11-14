import { BridgeValidationError } from "./commandErrors";
// Diagnostics bridge (Settings > About): the three read-only commands that
// say which build this is and how it is doing. Mirrors
// `get_desktop_build_provenance`, `get_network_diagnostic` and
// `get_account_sync_diagnostic`, registered from `src-tauri/src/lib.rs` and
// defined, with their DTOs, in `src-tauri/src/commands.rs`.
//
// Nothing here is an id or a secret: the backend already reduces both
// diagnostics to counters and closed codes (its own test pins that the network
// one carries no account, device or endpoint id, address, relay URL or path),
// and the build carries two hashes. A diagnostic is best effort, so unlike the
// other bridges this one ignores keys it does not know: a newer backend adding
// a field never blanks the page, and an ignored key never reaches the page or
// its report. Every known field is still checked, and a field that is missing or
// malformed rejects the whole answer. A code is a short snake_case word the
// backend picked; the UI shows it as it is, with its own words where it has some.

import { invoke } from "@tauri-apps/api/core";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertSafeCount,
  record,
  U16_MAX,
  U32_MAX,
} from "./scopedValidation";

export const WORKTREE_STATES = ["clean", "dirty", "exported"] as const;

export type WorktreeState = (typeof WORKTREE_STATES)[number];

/** Which build this is (`DesktopBuildProvenance`). */
export interface DesktopBuildProvenance {
  /** The commit the build was made from: 40 lowercase hex characters. */
  sourceSha: string;
  worktreeState: WorktreeState;
  /** The cargo profile, `release` or `debug`. */
  profile: string;
  /** The desktop's cargo features, in name order (`custom-protocol`, `webdriver`). */
  features: string[];
  /** The bundled frontend's SHA-256: 64 lowercase hex characters. */
  frontendDistSha256: string;
}

/** How many routes the account network holds, and how many of their peers have no address yet. */
export interface NetworkRouteDiagnostic {
  deliveryRoutes: number;
  directOnlyPeers: number;
  unresolvedDeliveryPeers: number;
  manifestRefreshRoutes: number;
  unresolvedManifestDevices: number;
  accountSyncRoutes: number;
  unresolvedAccountSyncDevices: number;
}

/**
 * The last delivery retry pass. The backend leaves out the `representative*` and
 * `retained*` fields it has nothing to name for.
 */
export interface DeliveryRetryDiagnostic {
  trigger: string;
  routesConsidered: number;
  attempted: number;
  delivered: number;
  deferred: number;
  unsupported: number;
  mailboxAcknowledged: number;
  mailboxFailed: number;
  failedRoutes: number;
  exactBackoffWaiting: number;
  representativeBackoffLane: string | null;
  representativeBackoffAttemptCount: number | null;
  representativeBackoffDeadline: string | null;
  representativeFailureLane: string | null;
  representativeFailureStage: string | null;
  representativeFailureCode: number | null;
  retainedFailureLane: string | null;
  retainedFailureStage: string | null;
  retainedFailureCode: number | null;
}

/** One start, stop or restart of the desktop's network owner, as its trace kept it. */
export interface NetworkLifecycleEvent {
  eventSequence: number;
  /** A coarse time since the trace began, not a wall-clock time. */
  relativeMonotonicBucket: number;
  desktopSessionOrdinal: number;
  networkGeneration: number;
  transitionId: number;
  accountState: string;
  ownerBefore: string;
  operation: string;
  primaryOutcome: string;
  cleanupDisposition: string;
  cleanupWriter: string;
  childRuntime: string | null;
  joinOutcome: string;
  callerCancelled: boolean;
  ownerAfter: string;
  firstAmbiguous: boolean;
}

export interface NetworkLifecycleTrace {
  /** The most events the trace keeps. */
  capacity: number;
  /** Events pushed out of the trace by newer ones. */
  dropped: number;
  firstAmbiguous: NetworkLifecycleEvent | null;
  /** Oldest first. */
  events: NetworkLifecycleEvent[];
}

export interface NetworkDiagnostic {
  routes: NetworkRouteDiagnostic | null;
  delivery: DeliveryRetryDiagnostic | null;
  /** The coarse network state, as the app snapshot names it (`ready`, `starting`, ...). */
  networkState: string;
  networkFailure: string | null;
  networkOwner: string;
  lastRefreshFailure: string | null;
  lifecycle: NetworkLifecycleTrace;
  /** The families of the latest rejected friend packets (`carrier`, `sender_authority`, ...). */
  friendPacketRejections: string[];
  /**
   * The latest Space file transfers, oldest first (#213); empty from a backend without them.
   * Always set by `parseNetworkDiagnostic`; optional only so older typed fixtures still build.
   */
  attachmentTransfers?: AttachmentTransferDiagnostic[];
}

/** One Space file transfer (#213). */
export interface AttachmentTransferDiagnostic {
  /** Ciphertext bytes it fetched. */
  bytes: number;
  elapsedMs: number;
  bytesPerSecond: number;
  ranges: number;
  holders: number;
  /** `direct`, `relay`, `mixed` or `unknown`: the holders' blob connections when it ended. */
  transport: string;
  rttMs: number | null;
  meanRangeMs: number;
  /** Span attempts that ended without delivering and were planned again. */
  retries: number;
  /** Span attempts that stopped making progress. */
  stalls: number;
  /** Whether it ended with the whole file. */
  complete: boolean;
}

/** The latest account sync pass between this account's devices. */
export interface AccountSyncReport {
  routesConsidered: number;
  succeeded: number;
  deferred: number;
  failed: number;
  documentsProcessed: number;
  accountCoreAppliedChanges: number;
  accountCoreSentBytes: number;
  accountCoreReceivedBytes: number;
  localStateFailures: number;
  routeUnavailableFailures: number;
  peerAuthorityFailures: number;
  catalogFailures: number;
  peerGovernanceFailures: number;
  deviceSyncFailures: number;
  manifestRefreshFailures: number;
  runtimeTaskFailures: number;
  attemptTimeoutFailures: number;
  /** Contacts the pass left out (0 when a backend does not report it). */
  skippedContacts: number;
  lastCatalogFailure: string | null;
  lastPeerGovernanceFailure: string | null;
  lastDeviceSyncFailure: string | null;
}

/** One device sync attempt from the local activity log. */
export interface DeviceSyncRecord {
  occurredAtMs: number;
  direction: string;
  outcome: string;
  byteCount: number;
}

export interface AccountSyncDiagnostic {
  trigger: string;
  report: AccountSyncReport;
  routes: NetworkRouteDiagnostic | null;
  /** The latest records, newest first. */
  deviceSync: DeviceSyncRecord[];
}

// -- Parsing --

const HEX_40 = /^[0-9a-f]{40}$/u;
const HEX_64 = /^[0-9a-f]{64}$/u;
const CODE = /^[A-Za-z0-9_.:-]{1,96}$/u;

/** Typed reads of one object's known keys; an unknown key is never read. */
function fields(value: unknown, context: string) {
  const source = record(value, context);
  const at = (key: string) => `${context} ${key}`;
  const absent = (key: string) => source[key] === null || source[key] === undefined;
  const count = (key: string, max?: number): number => {
    const found = source[key];
    assertSafeCount(found, at(key), max);
    return found;
  };
  const code = (key: string): string => {
    const found = source[key];
    if (typeof found !== "string" || !CODE.test(found)) throw new BridgeValidationError(`${at(key)} is invalid`);
    return found;
  };
  return {
    /** The value under `key`, for a nested object or list. */
    raw: (key: string): unknown => source[key],
    /** The key's object, or `null`; a missing key rejects. */
    object: <T>(key: string, parse: (value: unknown, context: string) => T): T | null =>
      source[key] === null ? null : parse(source[key], at(key)),
    u16: (key: string): number => count(key, U16_MAX),
    u32: (key: string): number => count(key, U32_MAX),
    u64: (key: string): number => count(key),
    code,
    flag: (key: string): boolean => {
      const found = source[key];
      assertBoolean(found, at(key));
      return found;
    },
    hex: (key: string, pattern: RegExp): string => {
      const found = source[key];
      if (typeof found !== "string" || !pattern.test(found)) {
        throw new BridgeValidationError(`${at(key)} is invalid`);
      }
      return found;
    },
    optionalCode: (key: string): string | null => (absent(key) ? null : code(key)),
    optionalU16: (key: string): number | null => (absent(key) ? null : count(key, U16_MAX)),
    optionalU32: (key: string): number | null => (absent(key) ? null : count(key, U32_MAX)),
  };
}

export function parseDesktopBuildProvenance(value: unknown): DesktopBuildProvenance {
  const context = "Desktop build provenance response";
  const build = fields(value, context);
  const worktreeState = build.raw("worktreeState");
  assertClosedValue(worktreeState, WORKTREE_STATES, `${context} worktreeState`);
  return {
    sourceSha: build.hex("sourceSha", HEX_40),
    worktreeState,
    profile: build.code("profile"),
    features: array(build.raw("features"), `${context} features`).map((feature) => {
      if (typeof feature !== "string" || !CODE.test(feature)) {
        throw new BridgeValidationError(`${context} feature is invalid`);
      }
      return feature;
    }),
    frontendDistSha256: build.hex("frontendDistSha256", HEX_64),
  };
}

function parseRoutes(value: unknown, context: string): NetworkRouteDiagnostic {
  const routes = fields(value, context);
  return {
    deliveryRoutes: routes.u16("deliveryRoutes"),
    directOnlyPeers: routes.u16("directOnlyPeers"),
    unresolvedDeliveryPeers: routes.u16("unresolvedDeliveryPeers"),
    manifestRefreshRoutes: routes.u16("manifestRefreshRoutes"),
    unresolvedManifestDevices: routes.u16("unresolvedManifestDevices"),
    accountSyncRoutes: routes.u16("accountSyncRoutes"),
    unresolvedAccountSyncDevices: routes.u16("unresolvedAccountSyncDevices"),
  };
}

function parseDelivery(value: unknown, context: string): DeliveryRetryDiagnostic {
  const delivery = fields(value, context);
  return {
    trigger: delivery.code("trigger"),
    routesConsidered: delivery.u32("routesConsidered"),
    attempted: delivery.u32("attempted"),
    delivered: delivery.u32("delivered"),
    deferred: delivery.u32("deferred"),
    unsupported: delivery.u32("unsupported"),
    mailboxAcknowledged: delivery.u32("mailboxAcknowledged"),
    mailboxFailed: delivery.u32("mailboxFailed"),
    failedRoutes: delivery.u32("failedRoutes"),
    exactBackoffWaiting: delivery.u32("exactBackoffWaiting"),
    representativeBackoffLane: delivery.optionalCode("representativeBackoffLane"),
    representativeBackoffAttemptCount: delivery.optionalU32("representativeBackoffAttemptCount"),
    representativeBackoffDeadline: delivery.optionalCode("representativeBackoffDeadline"),
    representativeFailureLane: delivery.optionalCode("representativeFailureLane"),
    representativeFailureStage: delivery.optionalCode("representativeFailureStage"),
    representativeFailureCode: delivery.optionalU16("representativeFailureCode"),
    retainedFailureLane: delivery.optionalCode("retainedFailureLane"),
    retainedFailureStage: delivery.optionalCode("retainedFailureStage"),
    retainedFailureCode: delivery.optionalU16("retainedFailureCode"),
  };
}

function parseLifecycleEvent(value: unknown, context: string): NetworkLifecycleEvent {
  const event = fields(value, context);
  return {
    eventSequence: event.u64("eventSequence"),
    relativeMonotonicBucket: event.u64("relativeMonotonicBucket"),
    desktopSessionOrdinal: event.u64("desktopSessionOrdinal"),
    networkGeneration: event.u64("networkGeneration"),
    transitionId: event.u64("transitionId"),
    accountState: event.code("accountState"),
    ownerBefore: event.code("ownerBefore"),
    operation: event.code("operation"),
    primaryOutcome: event.code("primaryOutcome"),
    cleanupDisposition: event.code("cleanupDisposition"),
    cleanupWriter: event.code("cleanupWriter"),
    childRuntime: event.optionalCode("childRuntime"),
    joinOutcome: event.code("joinOutcome"),
    callerCancelled: event.flag("callerCancelled"),
    ownerAfter: event.code("ownerAfter"),
    firstAmbiguous: event.flag("firstAmbiguous"),
  };
}

function parseLifecycle(value: unknown, context: string): NetworkLifecycleTrace {
  const trace = fields(value, context);
  return {
    capacity: trace.u16("capacity"),
    dropped: trace.u64("dropped"),
    firstAmbiguous: trace.object("firstAmbiguous", parseLifecycleEvent),
    events: array(trace.raw("events"), `${context} events`).map((event) =>
      parseLifecycleEvent(event, `${context} event`),
    ),
  };
}

export function parseNetworkDiagnostic(value: unknown): NetworkDiagnostic {
  const context = "Network diagnostic response";
  const diagnostic = fields(value, context);
  const lifecycle = diagnostic.object("lifecycle", parseLifecycle);
  if (lifecycle === null) throw new BridgeValidationError(`${context} lifecycle is invalid`);
  return {
    routes: diagnostic.object("routes", parseRoutes),
    delivery: diagnostic.object("delivery", parseDelivery),
    networkState: diagnostic.code("networkState"),
    networkFailure: diagnostic.optionalCode("networkFailure"),
    networkOwner: diagnostic.code("networkOwner"),
    lastRefreshFailure: diagnostic.optionalCode("lastRefreshFailure"),
    lifecycle,
    friendPacketRejections: array(
      diagnostic.raw("friendPacketRejections"),
      `${context} friendPacketRejections`,
    ).map((rejection) =>
      fields(rejection, `${context} friendPacketRejection`).code("failureFamily"),
    ),
    attachmentTransfers:
      diagnostic.raw("attachmentTransfers") === undefined
        ? []
        : array(diagnostic.raw("attachmentTransfers"), `${context} attachmentTransfers`).map(
            (transfer) => parseAttachmentTransfer(transfer, `${context} attachmentTransfer`),
          ),
  };
}

function parseAttachmentTransfer(value: unknown, context: string): AttachmentTransferDiagnostic {
  const transfer = fields(value, context);
  return {
    bytes: transfer.u64("bytes"),
    elapsedMs: transfer.u64("elapsedMs"),
    bytesPerSecond: transfer.u64("bytesPerSecond"),
    ranges: transfer.u32("ranges"),
    holders: transfer.u16("holders"),
    transport: transfer.code("transport"),
    rttMs: transfer.optionalU32("rttMs"),
    meanRangeMs: transfer.u32("meanRangeMs"),
    retries: transfer.u32("retries"),
    stalls: transfer.u32("stalls"),
    complete: transfer.flag("complete"),
  };
}

function parseSyncReport(value: unknown, context: string): AccountSyncReport {
  const report = fields(value, context);
  return {
    routesConsidered: report.u32("routesConsidered"),
    succeeded: report.u32("succeeded"),
    deferred: report.u32("deferred"),
    failed: report.u32("failed"),
    documentsProcessed: report.u32("documentsProcessed"),
    accountCoreAppliedChanges: report.u32("accountCoreAppliedChanges"),
    accountCoreSentBytes: report.u64("accountCoreSentBytes"),
    accountCoreReceivedBytes: report.u64("accountCoreReceivedBytes"),
    localStateFailures: report.u32("localStateFailures"),
    routeUnavailableFailures: report.u32("routeUnavailableFailures"),
    peerAuthorityFailures: report.u32("peerAuthorityFailures"),
    catalogFailures: report.u32("catalogFailures"),
    peerGovernanceFailures: report.u32("peerGovernanceFailures"),
    deviceSyncFailures: report.u32("deviceSyncFailures"),
    manifestRefreshFailures: report.u32("manifestRefreshFailures"),
    runtimeTaskFailures: report.u32("runtimeTaskFailures"),
    attemptTimeoutFailures: report.u32("attemptTimeoutFailures"),
    skippedContacts: report.u32("skippedContacts"),
    lastCatalogFailure: report.optionalCode("lastCatalogFailure"),
    lastPeerGovernanceFailure: report.optionalCode("lastPeerGovernanceFailure"),
    lastDeviceSyncFailure: report.optionalCode("lastDeviceSyncFailure"),
  };
}

function parseDeviceSyncRecord(value: unknown, context: string): DeviceSyncRecord {
  const entry = fields(value, context);
  return {
    occurredAtMs: entry.u64("occurredAtMs"),
    direction: entry.code("direction"),
    outcome: entry.code("outcome"),
    byteCount: entry.u64("byteCount"),
  };
}

/** `null` when no account sync has run yet (the command answers `None`). */
export function parseAccountSyncDiagnostic(value: unknown): AccountSyncDiagnostic | null {
  if (value === null) return null;
  const context = "Account sync diagnostic response";
  const diagnostic = fields(value, context);
  const report = diagnostic.object("report", parseSyncReport);
  if (report === null) throw new BridgeValidationError(`${context} report is invalid`);
  return {
    trigger: diagnostic.code("trigger"),
    report,
    routes: diagnostic.object("routes", parseRoutes),
    deviceSync: array(diagnostic.raw("deviceSync"), `${context} deviceSync`).map((entry) =>
      parseDeviceSyncRecord(entry, `${context} deviceSync record`),
    ),
  };
}

// -- Commands --

export async function getDesktopBuildProvenance(): Promise<DesktopBuildProvenance> {
  return invoke<unknown>("get_desktop_build_provenance").then(parseDesktopBuildProvenance);
}

export async function getNetworkDiagnostic(): Promise<NetworkDiagnostic> {
  return invoke<unknown>("get_network_diagnostic").then(parseNetworkDiagnostic);
}

/** The latest account sync pass, or `null` before one ran. */
export async function getAccountSyncDiagnostic(): Promise<AccountSyncDiagnostic | null> {
  return invoke<unknown>("get_account_sync_diagnostic").then(parseAccountSyncDiagnostic);
}
