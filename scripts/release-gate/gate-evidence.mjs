// Pure release-gate evidence rules, safe to test without Playwright or a built app.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import path from "node:path";

export const GATE_ROOT = path.resolve("target/updater-evidence/release-gate");
export const SEMVER = /^\d+\.\d+\.\d+$/u;
const SHA256 = /^[0-9a-f]{64}$/u;
const SOURCE_SHA = /^[0-9a-f]{40}$/u;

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
    "downgrade-refused",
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
 * Tables whose digest differs, is missing on either side, or whose name is
 * missing from either fingerprint. `dataTableNames` comes from the store's own
 * schema, so a new table is compared without a hand-kept JS allowlist.
 */
export function userTableChanges(before, after) {
  const names = new Set([
    ...(before?.dataTableNames ?? []),
    ...(after?.dataTableNames ?? []),
  ]);
  return [...names]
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
