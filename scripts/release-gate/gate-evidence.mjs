// Pure release-gate evidence rules, safe to test without Playwright or a built app.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import path from "node:path";

export const GATE_ROOT = path.resolve("target/updater-evidence/release-gate");
export const SEMVER = /^\d+\.\d+\.\d+$/u;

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

export function validateEvidence(value, { platform, fromVersion, toVersion }) {
  const problems = [];
  if (value?.schemaVersion !== 1) problems.push("evidence schemaVersion must be 1");
  if (value?.platform !== platform) problems.push(`evidence platform must be ${platform}`);
  if (value?.fromVersion !== fromVersion) problems.push(`evidence fromVersion must be ${fromVersion}`);
  if (value?.toVersion !== toVersion) problems.push(`evidence toVersion must be ${toVersion}`);
  if (value?.passed !== true) problems.push("evidence passed is not true");
  if (typeof value?.finishedAt !== "string" || value.finishedAt.length === 0) {
    problems.push("evidence has no finishedAt timestamp");
  }
  if (!Array.isArray(value?.checks) || value.checks.length === 0) {
    problems.push("evidence has no checks");
  } else {
    for (const check of value.checks) {
      if (typeof check?.id !== "string" || check.id.length === 0) {
        problems.push("a check has no id");
      } else if (check.passed !== true) {
        problems.push(`check ${check.id} did not pass`);
      }
    }
  }
  return problems;
}

export function sha256Bytes(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}
