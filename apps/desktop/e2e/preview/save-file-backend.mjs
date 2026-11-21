// The commands that write a file the user picks (`saveFilesBridge.ts`, test round 1, T26 and J),
// and the three read-only diagnostics Settings > About shows beside them (`diagnosticsBridge.ts`,
// X1). No dialog opens and nothing is written: a save answers the path a user would have picked,
// after the time a dialog takes.
//
// `save_logs` answers a path in Documents; `save_recovery_words` refuses what the backend would
// (`recovery_words_invalid`: not 12 or 24 words) and never keeps the words. A test page can make
// the next call cancel the dialog with
// `__HUB_PREVIEW__.backend.invoke("preview_cancel_next_save")`, and a failure comes from the
// harness's own `failNext(command)`.

import { hexId } from "./ids.mjs";

/** How long the preview's dialog stays open. */
const DIALOG_MS = 700;

const SOURCE_SHA = hexId("preview:build:source").slice(0, 40);
const FRONTEND_SHA = hexId("preview:build:frontend");

const ROUTES = {
  deliveryRoutes: 3,
  directOnlyPeers: 1,
  unresolvedDeliveryPeers: 0,
  manifestRefreshRoutes: 2,
  unresolvedManifestDevices: 0,
  accountSyncRoutes: 1,
  unresolvedAccountSyncDevices: 0,
};

const NETWORK_DIAGNOSTIC = {
  routes: ROUTES,
  delivery: null,
  networkState: "ready",
  networkFailure: null,
  networkOwner: "full",
  lastRefreshFailure: null,
  lifecycle: { capacity: 32, dropped: 0, firstAmbiguous: null, events: [] },
  friendPacketRejections: [],
  attachmentTransfers: [
    { bytes: 2_481_337, elapsedMs: 1_240, bytesPerSecond: 2_001_078, ranges: 4, holders: 2,
      transport: "direct", rttMs: 24, meanRangeMs: 310, complete: true },
    { bytes: 33_554_432, elapsedMs: 18_400, bytesPerSecond: 1_823_610, ranges: 12, holders: 3,
      transport: "mixed", rttMs: 68, meanRangeMs: 1_530, complete: false },
  ],
};

const SYNC_DIAGNOSTIC = {
  trigger: "interval",
  report: {
    routesConsidered: 3,
    succeeded: 3,
    deferred: 0,
    failed: 0,
    documentsProcessed: 18,
    accountCoreAppliedChanges: 2,
    accountCoreSentBytes: 4096,
    accountCoreReceivedBytes: 8192,
    localStateFailures: 0,
    routeUnavailableFailures: 0,
    peerAuthorityFailures: 0,
    catalogFailures: 0,
    peerGovernanceFailures: 0,
    deviceSyncFailures: 0,
    manifestRefreshFailures: 0,
    runtimeTaskFailures: 0,
    attemptTimeoutFailures: 0,
    skippedContacts: 0,
    lastCatalogFailure: null,
    lastPeerGovernanceFailure: null,
    lastDeviceSyncFailure: null,
  },
  routes: ROUTES,
  deviceSync: [],
};

const WORD_COUNTS = [12, 24];

/** The app's health (R-STORE-8) answering `attention`: a quiet device for none. */
function appHealth(attention) {
  const degraded = attention.includes("store_degraded");
  return {
    store: {
      tables: degraded
        ? [{ table: "peer_governance", state: "degraded", reason: "a row does not decode" }]
        : [],
      deferredAuditsDone: true,
      storage: {
        budgetBytes: 16 * 1024 ** 3,
        ownBytes: attention.includes("storage_full") ? 17 * 1024 ** 3 : 512 * 1024 ** 2,
        cacheBytes: 0,
        pendingBytes: 0,
        full: attention.includes("storage_full"),
      },
    },
    subsystems: attention.includes("subsystem_stopped")
      ? [{ subsystem: "mailbox_poll", error: "the mailbox stopped answering", retrying: false }]
      : [],
    attention,
  };
}

/** The wait of a dialog, on the harness's clock. */
function dialog(context, value) {
  return new Promise((resolve) => context.later(() => resolve(value), DIALOG_MS));
}

let backupImportPending = false;
let backupFriendsEnabled = true;
let ownBackupAtMs = null;
const backupBuddies = [];

function backupImport(accountId) {
  return {
    owner: accountId, versionCounter: "3", versionRelation: "newer", ciphertextHash: "ab".repeat(32),
    contacts: 12, blocks: 2, spaces: 3, recordsMerged: 40, recordsLeft: 0, lanesMerged: 12, lanesLeft: 0,
    preferences: null, settingsSkipped: [],
  };
}

function backupStatus() {
  return {
    importPending: backupImportPending,
    ownBackup: ownBackupAtMs === null ? null : { versionCounter: "4", createdAtMs: ownBackupAtMs, bytes: 48_213 },
    buddies: structuredClone(backupBuddies),
    enabled: backupFriendsEnabled,
    waitingForUnlock: false,
    heldForOthers: backupBuddies.filter((buddy) => buddy.holdingBytes !== null).length,
    heldBytes: backupBuddies.reduce((total, buddy) => total + (buddy.holdingBytes ?? 0), 0),
    unverified: false,
    oldBackupsKept: false,
  };
}

export function saveFileHandlers(context) {
  let cancelNext = false;
  let healthAttention = [];
  const exportModes = ["saved", "waiting_unlock", "durability_unconfirmed", "cancelled", "stale", "too_large", "incomplete"];
  const initialExportMode = typeof window === "undefined" ? null : new URLSearchParams(window.location.search).get("accountExport");
  let accountExportMode = exportModes.includes(initialExportMode) ? initialExportMode : "saved";

  function answer(fileName) {
    if (cancelNext) {
      cancelNext = false;
      return dialog(context, null);
    }
    return dialog(context, { destination: `C:\\Users\\Deniz\\Documents\\${fileName}` });
  }

  return {
    get_desktop_build_provenance() {
      return {
        sourceSha: SOURCE_SHA,
        worktreeState: "clean",
        profile: "release",
        features: ["custom-protocol"],
        frontendDistSha256: FRONTEND_SHA,
      };
    },
    get_network_diagnostic() {
      return structuredClone(NETWORK_DIAGNOSTIC);
    },
    get_account_sync_diagnostic() {
      return structuredClone(SYNC_DIAGNOSTIC);
    },
    get_app_health() {
      return appHealth([...healthAttention]);
    },
    /**
     * From the console: what the next health reads need attention for, any of
     * `store_degraded`, `storage_full` and `subsystem_stopped` in that order.
     */
    preview_set_app_health(args) {
      healthAttention = Array.isArray(args.attention) ? args.attention : [];
      return null;
    },
    // Preview-only: no root unlock, export Crypto, dialog or filesystem calls.
    // Mode can be changed from __HUB_PREVIEW__.backend.invoke before clicking
    // the actual Privacy export control, in either locale/appearance.
    preview_set_account_export_mode(args) {
      if (!exportModes.includes(args.mode)) throw { code: "account_export_preferences_invalid" };
      accountExportMode = args.mode;
      return null;
    },
    // Account backup import and backup buddies: counts only, no file picker, root unlock,
    // decryption or friend transfer. Preferences come back as null, so nothing is stored.
    async import_account_backup(args) {
      await dialog(context, null);
      return backupImport(args.accountId);
    },
    resume_account_backup_import(args) {
      backupImportPending = false;
      return backupImport(args.accountId);
    },
    finish_account_backup_import() {
      return null;
    },
    async stage_restore_account_backup() {
      await dialog(context, null);
      backupImportPending = true;
      return "3";
    },
    preview_seed_backup(args) {
      backupBuddies.splice(0, backupBuddies.length, ...structuredClone(args.buddies ?? []));
      backupFriendsEnabled = args.enabled === true; ownBackupAtMs = Date.now(); return null;
    },
    account_backup_status() {
      return backupStatus();
    },
    set_backup_buddies(args) {
      for (const peer of args.peerAccountIds ?? []) {
        const existing = backupBuddies.find((buddy) => buddy.accountId === peer);
        if (existing !== undefined) existing.trusted = args.trusted === true;
        else backupBuddies.push({ accountId: peer, trusted: args.trusted === true, trustsBack: false, verifiedAtMs: null, holdingBytes: null });
      }
      return backupStatus();
    },
    set_backup_friends_enabled(args) {
      backupFriendsEnabled = args.enabled === true;
      return backupStatus();
    },
    persist_backup_preferences() {
      return null;
    },
    back_up_to_buddies() {
      ownBackupAtMs = Date.now();
      return backupStatus();
    },
    async export_account_backup(args) {
      if (!args.input || typeof args.input.accountId !== "string" || !Array.isArray(args.input.documents)) {
        throw { code: "account_export_preferences_invalid" };
      }
      // Password input is ignored and never retained by the mock.
      if (["waiting_unlock", "stale", "too_large", "incomplete"].includes(accountExportMode)) {
        throw { code: `account_export_${accountExportMode}` };
      }
      if (accountExportMode === "cancelled") return dialog(context, null);
      await dialog(context, null);
      return { destination: "/Preview/yappers-account-backup.yabk", durable: accountExportMode === "saved" };
    },
    save_logs(args) {
      if (typeof args.diagnostics !== "string") throw { code: "save_file_write_failed" };
      return answer("hub-logs-20260930-101500.txt");
    },
    export_logs() {
      return answer("yappers-logs-20261101-101500.zip");
    },
    /** The hidden "/send-diags": a small stand-in archive (an empty ZIP's end record). */
    diagnostics_archive(args) {
      if (typeof args.report !== "string") throw { code: "save_file_write_failed" };
      const end = new Uint8Array(22);
      end.set([0x50, 0x4b, 0x05, 0x06]);
      return end.buffer;
    },
    save_recovery_words(args) {
      const count = String(args.words ?? "").trim().split(/\s+/u).filter(Boolean).length;
      if (!WORD_COUNTS.includes(count)) throw { code: "recovery_words_invalid" };
      return answer("hub-recovery-words.txt");
    },
    /** From the console: the next save's dialog is cancelled. */
    preview_cancel_next_save() {
      cancelNext = true;
      return null;
    },
  };
}
