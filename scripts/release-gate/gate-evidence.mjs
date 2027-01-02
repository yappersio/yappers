// Pure release-gate evidence rules, safe to test without Playwright or a built app.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import path from "node:path";

export const GATE_ROOT = path.resolve("target/updater-evidence/release-gate");
export const SEMVER = /^\d+\.\d+\.\d+$/u;
const SHA256 = /^[0-9a-f]{64}$/u;
const SOURCE_SHA = /^[0-9a-f]{40}$/u;

/** The reviewed operational tables both gate sides must exclude. */
const OPERATIONAL_TABLES = new Set([
  "account_view_dirty_peers",
  "account_view_header",
  "account_view_peers",
  "account_view_state",
  "audio_sessions",
  "content_lease_contents",
  "content_lease_expiries",
  "content_leases",
  "content_pin_due",
  "content_pin_reconciliation",
  "content_pin_usage",
  "device_routes",
  "document_account_index",
  "hub_card_current",
  "hub_cards",
  "inbox",
  "inbox_compaction",
  "inbox_receipts",
  "inbox_retention",
  "inbox_usage",
  "local_diagnostic_allocators",
  "local_diagnostics",
  "local_hub_cards",
  "local_packet_activity",
  "local_source_heads",
  "local_source_log",
  "local_source_prune_cursors",
  "local_source_usage",
  "mailbox_acquisition_budgets",
  "mailbox_acquisition_evidence",
  "mailbox_authorities",
  "mailbox_checks",
  "mailbox_control",
  "mailbox_control_jobs",
  "mailbox_fetch_evidence",
  "mailbox_fetch_hints",
  "mailbox_own_grants",
  "mailbox_quarantine",
  "mailbox_quarantine_usage",
  "mailbox_receipt_evidence",
  "mailbox_receipt_intents",
  "mailbox_receipt_usage",
  "mailbox_receive_ack_due",
  "mailbox_receive_acks",
  "mailbox_receive_identities",
  "mailbox_receive_skips",
  "mailbox_receive_usage",
  "mailbox_restore_jobs",
  "mailbox_restore_pages",
  "mailbox_retained_secrets",
  "mailbox_send_artifact",
  "mailbox_send_created",
  "mailbox_send_due",
  "mailbox_send_inner",
  "mailbox_send_meta",
  "mailbox_send_usage",
  "mailbox_store_control",
  "mailbox_sync",
  "mailbox_tickets",
  "mailbox_updates",
  "message_archive_copied_order",
  "message_archive_cursors",
  "message_archive_incoming_tips",
  "message_archive_log",
  "message_archive_log_meta",
  "message_archive_pending",
  "message_archive_pending_cleanup",
  "message_archive_poll_tallies",
  "message_archive_usage",
  "meta",
  "mirror_content_interests",
  "mirror_room_interests",
  "mirror_room_progress",
  "outbox",
  "outbox_attempts",
  "outbox_pending_due",
  "outbox_pending_routes",
  "outbox_receipts",
  "outbox_revisions",
  "outbox_terminal_index",
  "outbox_usage",
  "packet_allocators",
  "peer_device_first_seen",
  "peer_governance_directory_usage",
  "peer_governance_evidence",
  "peer_governance_frontier",
  "peer_governance_refresh",
  "peer_governance_room_recency",
  "peer_governance_staging",
  "peer_governance_usage",
  "peer_sync_states",
  "physical_blob_eligible",
  "physical_blob_gc_claims",
  "physical_blob_lease_blobs",
  "physical_blob_lease_expiries",
  "physical_blob_leases",
  "profile_cache",
  "profile_search_index",
  "receipt_allocators",
  "replay",
  "replay_bindings",
  "replay_order",
  "replay_usage",
  "room_scoped_backfill_cursors",
  "room_scoped_chain_touches",
  "room_scoped_decrypt_queue",
  "room_scoped_delivery_watermarks",
  "room_scoped_history_window",
  "room_scoped_last_seen",
  "room_scoped_late_unread",
  "room_scoped_poll_tallies",
  "room_scoped_poll_voters",
  "room_scoped_read_markers",
  "room_scoped_touches",
  "space_wake_cleared_registration_counts",
  "space_wake_cleared_registrations",
  "space_wake_members",
  "space_wake_registration_counts",
  "space_wake_registrations",
  "space_wake_routes",
  "store_audit_state",
]);

/** Every check a passing gate must record; a missing or invented id refuses the evidence. */
export const PLATFORM_CHECKS = {
  windows: [
    "install-from",
    "seed-account",
    "seed-friend",
    "seed-dm-file",
    "seed-space",
    "seed-settings",
    "seed-locked-chat",
    "seed-mini-app",
    "fingerprint-before",
    "sample-before",
    "refusal-offline",
    "refusal-tampered-signature",
    "refusal-tampered-artifact",
    "refusal-other-key",
    "refusal-truncated-download",
    "refusal-downgrade",
    "cancel-download",
    "rollback-broken-installer",
    "interrupt-download",
    "interrupt-install",
    "update-data-survives",
    "downgrade-keeps-data",
    "retry-after-downgrade",
  ],
  android: [
    "install-from",
    "seed-data",
    "fingerprint-before",
    "cancel-download",
    "refuse-wrong-sha256",
    "update-data-survives",
    "refuse-other-cert",
    "data-after-refusal",
  ],
  macos: [
    "signatures",
    "manifest",
    "archive",
    "data-before",
    "data-tables",
    "update-version",
    "data-after",
    "owner-data-check",
    "webkit-restore",
  ],
};

/** The binary hashes each platform's evidence must carry. */
export const PLATFORM_BINARIES = {
  windows: [
    "fromInstallerSha256",
    "fromPayloadSha256",
    "toInstallerSha256",
    "toPayloadSha256",
  ],
  android: ["fromApkSha256", "toApkSha256"],
  macos: ["toArchiveSha256", "toAppSha256"],
};

export function assertSemver(value, label) {
  assert.match(value, SEMVER, `${label} must be a stable major.minor.patch version`);
}

/** `updater-gate-<from>-to-<to>.json`; Android and macOS add their platform. */
export function gateEvidenceFile(platform, fromVersion, toVersion) {
  assertSemver(fromVersion, "fromVersion");
  assertSemver(toVersion, "toVersion");
  const prefix = platform === "windows" ? "updater-gate" : `updater-gate-${platform}`;
  return `${prefix}-${fromVersion}-to-${toVersion}.json`;
}

/** A version below `fromVersion`; the updater must not offer or install it. */
export function downgradeVersion(fromVersion) {
  assertSemver(fromVersion, "fromVersion");
  return fromVersion === "0.0.0" ? "0.0.0-0" : "0.0.0";
}

export function evidencePath(platform, fromVersion, toVersion) {
  return path.join(GATE_ROOT, gateEvidenceFile(platform, fromVersion, toVersion));
}

function versionParts(version) {
  return version.split(".").map(Number);
}

function versionBefore(left, right) {
  const a = versionParts(left);
  const b = versionParts(right);
  for (let index = 0; index < 3; index += 1) {
    if (a[index] !== b[index]) return a[index] < b[index];
  }
  return false;
}

function timestamp(value, label, problems) {
  const parsed = typeof value === "string" ? Date.parse(value) : NaN;
  if (!Number.isFinite(parsed)) problems.push(`${label} must be an ISO-8601 timestamp`);
  return parsed;
}

export function validateEvidence(value, { platform, fromVersion, toVersion, sourceSha = null }) {
  const problems = [];
  if (value?.schemaVersion !== 1) problems.push("evidence schemaVersion must be 1");
  if (value?.platform !== platform) problems.push(`evidence platform must be ${platform}`);
  if (value?.fromVersion !== fromVersion) problems.push(`evidence fromVersion must be ${fromVersion}`);
  if (value?.toVersion !== toVersion) problems.push(`evidence toVersion must be ${toVersion}`);
  for (const version of [fromVersion, toVersion]) {
    if (!SEMVER.test(version)) problems.push(`evidence version ${version} is not stable`);
  }
  if (SEMVER.test(fromVersion) && SEMVER.test(toVersion) && !versionBefore(fromVersion, toVersion)) {
    problems.push("evidence fromVersion must be lower than toVersion");
  }
  if (!SOURCE_SHA.test(value?.sourceSha ?? "")) {
    problems.push("evidence sourceSha must be a 40-character lowercase commit hash");
  } else if (sourceSha && value.sourceSha !== sourceSha) {
    problems.push(`evidence sourceSha ${value.sourceSha} is not ${sourceSha}`);
  }
  if (value?.worktreeState !== "clean") {
    problems.push("evidence worktreeState must be clean");
  }
  if (platform === "windows" || platform === "android") {
    if (value?.fromTag !== `v${fromVersion}`) {
      problems.push(`evidence fromTag must be v${fromVersion}`);
    }
    if (!SOURCE_SHA.test(value?.fromTagSha ?? "")) {
      problems.push("evidence fromTagSha must be a 40-character lowercase commit hash");
    }
  }
  const started = timestamp(value?.startedAt, "evidence startedAt", problems);
  const finished = timestamp(value?.finishedAt, "evidence finishedAt", problems);
  if (Number.isFinite(started) && Number.isFinite(finished) && finished < started) {
    problems.push("evidence finishedAt is before startedAt");
  }
  if (value?.passed !== true) problems.push("evidence passed is not true");
  for (const key of PLATFORM_BINARIES[platform] ?? []) {
    if (!SHA256.test(value?.binaries?.[key] ?? "")) {
      problems.push(`evidence binary ${key} must be a SHA-256`);
    }
  }
  const expected = PLATFORM_CHECKS[platform] ?? [];
  if (!Array.isArray(value?.checks) || value.checks.length === 0) {
    problems.push("evidence has no checks");
  } else {
    const seen = new Set();
    for (const check of value.checks) {
      if (typeof check?.id !== "string" || check.id.length === 0) {
        problems.push("a check has no id");
        continue;
      }
      if (seen.has(check.id)) problems.push(`check ${check.id} is recorded twice`);
      seen.add(check.id);
      if (check.passed !== true) problems.push(`check ${check.id} did not pass`);
      if (typeof check.detail !== "string") problems.push(`check ${check.id} has no detail`);
    }
    for (const id of expected) {
      if (!seen.has(id)) problems.push(`check ${id} is missing`);
    }
    for (const id of seen) {
      if (!expected.includes(id)) problems.push(`check ${id} is not a known check id`);
    }
  }
  return problems;
}

/** Recompute the hashes the evidence names; a missing or changed file is a problem. */
export async function verifyEvidenceBinaries(evidence, files) {
  const problems = [];
  for (const [key, file] of Object.entries(files)) {
    let bytes;
    try {
      bytes = await readFile(file);
    } catch {
      problems.push(`binary ${key} is missing at ${file}`);
      continue;
    }
    const actual = sha256Bytes(bytes);
    if (evidence?.binaries?.[key] !== actual) {
      problems.push(`binary ${key} is ${actual}, evidence says ${evidence?.binaries?.[key]}`);
    }
  }
  return problems;
}

/**
 * Tables whose digest differs or is missing on either side. The set is the
 * before store's schema data tables minus the reviewed operational list, so a
 * table the old app wrote is compared even when the new app reclassifies it as
 * operational; the after map still carries every table's digest.
 */
export function userTableChanges(before, after) {
  return (before?.dataTableNames ?? [])
    .filter((name) => !OPERATIONAL_TABLES.has(name))
    .filter((name) => {
      const beforeDigest = before?.tableDigests?.[name];
      const afterDigest = after?.tableDigests?.[name];
      return (
        typeof beforeDigest !== "string" ||
        typeof afterDigest !== "string" ||
        beforeDigest !== afterDigest
      );
    })
    .sort();
}

/** Refuses a fingerprint whose two reads did not agree; a moving store proves nothing. */
export function assertSettled(fingerprint, message = "the store never settled") {
  assert.equal(fingerprint?.stable, true, message);
}

export function assertUserDataSame(before, after, message) {
  assert.ok(
    Array.isArray(before?.dataTableNames) && before.dataTableNames.length > 0,
    "the store reported no user-data tables",
  );
  if (Array.isArray(after?.operationalTableNames)) {
    assert.deepEqual(
      [...after.operationalTableNames].sort(),
      [...OPERATIONAL_TABLES].sort(),
      "the gate's operational table list differs from the running build",
    );
  }
  const changed = userTableChanges(before, after);
  assert.equal(
    changed.length,
    0,
    `${message} (${changed.join(", ") || "the data table map is missing"})`,
  );
}

export function sha256Bytes(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

/** Where the Android direct channel states the largest APK an update downloads. */
export const ANDROID_UPDATE_CAP_SOURCE = path.join(
  "apps",
  "desktop",
  "src-tauri",
  "gen",
  "android",
  "app",
  "src",
  "direct",
  "java",
  "io",
  "yappers",
  "app",
  "AndroidUpdateEngine.kt",
);

/**
 * The Android update download cap in bytes, read from the engine's own
 * `MAX_UPDATE_APK_BYTES` so the gate never holds a copy that could drift.
 */
export function androidUpdateCap(source) {
  const match = /\bMAX_UPDATE_APK_BYTES\s*=\s*([0-9_]+)L\b/u.exec(source);
  assert.ok(match, "the Android update engine states no MAX_UPDATE_APK_BYTES");
  const cap = Number(match[1].replaceAll("_", ""));
  assert.ok(Number.isSafeInteger(cap) && cap > 0, "the Android update cap is not a byte count");
  return cap;
}

/**
 * The fixture APKs, by path and size, that the app would refuse to download
 * as an update: anything over `cap`. The gate builds split release APKs that
 * fit; a debug or universal APK over the cap is a fixture problem, never a
 * reason to raise the cap.
 */
export function oversizedApks(sizes, cap) {
  return Object.entries(sizes)
    .filter(([, size]) => size > cap)
    .map(([file, size]) => `${file} is ${size} bytes, over the ${cap}-byte update cap`);
}
