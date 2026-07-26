import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { resolveSafeVisualArtifactPath } from "./artifact-paths.mjs";

export const CI_VISUAL_REPORT_SCHEMA_VERSION = 1;

export function expectedVisualFingerprint(environment) {
  return {
    os: structuredClone(environment.os),
    nodeVersion: environment.nodeVersion,
    playwrightCoreVersion: environment.playwrightCoreVersion,
    chromium: structuredClone(environment.chromium),
    headless: environment.headless,
    deviceScaleFactor: environment.deviceScaleFactor,
    locale: environment.locale,
    timezoneId: environment.timezoneId,
    fonts: environment.fonts.map((name) => ({ name, ready: true })),
  };
}

export function compareVisualFingerprints(expected, actual) {
  const mismatches = [];
  compareFingerprintValue(expected, actual, "", mismatches);
  return mismatches;
}

export function validateCiArtifactReport(report) {
  if (
    !isRecord(report) ||
    report.schemaVersion !== CI_VISUAL_REPORT_SCHEMA_VERSION ||
    report.mode !== "ci-artifact" ||
    !["enforced", "review_required"].includes(report.comparison) ||
    !["passed", "failed"].includes(report.status) ||
    !isRecord(report.manifest) ||
    !isRecord(report.fingerprint) ||
    !Array.isArray(report.fingerprint.mismatches) ||
    !Array.isArray(report.scenarios) ||
    !(report.failure === null || isRecord(report.failure))
  ) {
    throw new Error("Invalid CI visual artifact report");
  }
  if (
    report.comparison === "enforced" &&
    report.fingerprint.mismatches.length !== 0
  ) {
    throw new Error("Enforced CI visual report cannot contain fingerprint mismatches");
  }
  if (
    report.comparison === "review_required" &&
    report.fingerprint.mismatches.length === 0
  ) {
    throw new Error("Review-required CI visual report must list fingerprint mismatches");
  }
  return report;
}

export async function finalizeCiArtifactEvidence({
  currentRoot,
  manifest,
  expectedFingerprint,
  actualFingerprint,
  scenarios,
  compareScenario,
  priorFailure = null,
}) {
  const mismatches = compareVisualFingerprints(
    expectedFingerprint,
    actualFingerprint,
  );
  const comparison = mismatches.length === 0
    ? "enforced"
    : "review_required";
  let failure = priorFailure;
  if (failure === null && comparison === "enforced") {
    for (const scenario of scenarios) {
      try {
        const result = await compareScenario(scenario);
        scenario.comparison = summarizeComparison(result);
        if (!result.pass) {
          const error = new Error(
            `${scenario.id} differs by ${result.differingPixels} pixels`,
          );
          error.code = result.code;
          failure = error;
          break;
        }
      } catch (error) {
        failure = error;
        break;
      }
    }
  }
  const report = createCiArtifactReport({
    manifest,
    comparison,
    expectedFingerprint,
    actualFingerprint,
    mismatches,
    scenarios,
    failure,
  });
  await writeCiArtifactReport(currentRoot, report);
  if (failure !== null) throw failure;
  return report;
}

export async function writeCiArtifactFailureReport({
  currentRoot,
  manifest,
  expectedFingerprint,
  actualFingerprint,
  scenarios,
  failure,
}) {
  const mismatches = compareVisualFingerprints(
    expectedFingerprint,
    actualFingerprint,
  );
  const report = createCiArtifactReport({
    manifest,
    comparison: mismatches.length === 0 ? "enforced" : "review_required",
    expectedFingerprint,
    actualFingerprint,
    mismatches,
    scenarios,
    failure,
  });
  await writeCiArtifactReport(currentRoot, report);
  return report;
}

function createCiArtifactReport({
  manifest,
  comparison,
  expectedFingerprint,
  actualFingerprint,
  mismatches,
  scenarios,
  failure,
}) {
  return validateCiArtifactReport({
    schemaVersion: CI_VISUAL_REPORT_SCHEMA_VERSION,
    mode: "ci-artifact",
    generatedAt: new Date().toISOString(),
    comparison,
    status: failure === null ? "passed" : "failed",
    manifest: {
      schemaVersion: manifest.schemaVersion,
      sourceCommit: manifest.sourceCommit,
      scenarioCount: manifest.scenarios.length,
    },
    fingerprint: {
      expected: expectedFingerprint,
      actual: actualFingerprint,
      mismatches,
    },
    scenarios: scenarios.map((scenario) => ({
      id: scenario.id,
      currentPng: scenario.currentPng,
      semanticAssertions: scenario.semanticAssertions,
      comparison: scenario.comparison ?? null,
    })),
    failure: failure === null ? null : serializeFailure(failure),
  });
}

async function writeCiArtifactReport(currentRoot, report) {
  const safeRoot = await resolveSafeVisualArtifactPath(currentRoot);
  await mkdir(safeRoot, { recursive: true });
  await writeFile(
    await resolveSafeVisualArtifactPath(
      path.join(safeRoot, "run-report.json"),
    ),
    `${JSON.stringify(report, null, 2)}\n`,
    "utf8",
  );
}

function compareFingerprintValue(expected, actual, field, mismatches) {
  if (Array.isArray(expected)) {
    if (!Array.isArray(actual) || JSON.stringify(expected) !== JSON.stringify(actual)) {
      mismatches.push({ field, expected, actual });
    }
    return;
  }
  if (isRecord(expected)) {
    if (!isRecord(actual)) {
      mismatches.push({ field, expected, actual });
      return;
    }
    for (const key of Object.keys(expected)) {
      compareFingerprintValue(
        expected[key],
        actual[key],
        field === "" ? key : `${field}.${key}`,
        mismatches,
      );
    }
    return;
  }
  if (expected !== actual) mismatches.push({ field, expected, actual });
}

function summarizeComparison(result) {
  return {
    pass: result.pass,
    code: result.code,
    differingPixels: result.differingPixels,
    maxChannelDelta: result.maxChannelDelta,
  };
}

function serializeFailure(error) {
  return {
    name: error instanceof Error ? error.name : "Error",
    code:
      typeof error === "object" &&
      error !== null &&
      typeof error.code === "string"
        ? error.code
        : null,
    message: error instanceof Error ? error.message : String(error),
  };
}

function isRecord(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
