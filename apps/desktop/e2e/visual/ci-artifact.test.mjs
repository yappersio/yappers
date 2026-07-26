import { afterEach, describe, expect, it } from "vitest";
import { mkdir, mkdtemp, readFile, writeFile } from "node:fs/promises";
import path from "node:path";

import {
  compareVisualFingerprints,
  expectedVisualFingerprint,
  finalizeCiArtifactEvidence,
  validateCiArtifactReport,
} from "./ci-artifact.mjs";
import {
  removeSafeVisualArtifactTree,
  resolveSafeVisualArtifactPath,
  visualReportRoot,
} from "./artifact-paths.mjs";

const temporaryDirectories = [];
const environment = {
  os: {
    platform: "win32",
    architecture: "x64",
    contract: "Windows 10 x64",
  },
  nodeVersion: "22.20.0",
  playwrightCoreVersion: "1.61.0",
  chromium: { revision: "1228", version: "149.0.7827.55" },
  headless: true,
  deviceScaleFactor: 1,
  locale: "en-US",
  timezoneId: "Europe/Istanbul",
  fonts: ["Monda", "Fira Code"],
};
const manifest = {
  schemaVersion: 3,
  sourceCommit: "a5dc6d2",
  scenarios: [{ id: "home" }],
};

afterEach(async () => {
  await Promise.all(
    temporaryDirectories.splice(0).map((directory) =>
      removeSafeVisualArtifactTree(directory),
    ),
  );
});

describe("CI visual artifact evidence", () => {
  it("distinguishes matching and mismatching fingerprints", () => {
    const expected = expectedVisualFingerprint(environment);
    expect(compareVisualFingerprints(expected, structuredClone(expected))).toEqual([]);
    const actual = structuredClone(expected);
    actual.nodeVersion = "24.0.0";
    actual.fonts[1].ready = false;
    expect(compareVisualFingerprints(expected, actual)).toEqual([
      {
        field: "nodeVersion",
        expected: "22.20.0",
        actual: "24.0.0",
      },
      {
        field: "fonts",
        expected: expected.fonts,
        actual: actual.fonts,
      },
    ]);
  });

  it("writes review-required evidence without comparing or touching baselines", async () => {
    const root = await temporaryRoot();
    const baseline = path.join(root, "committed-baseline.png");
    await writeFile(baseline, "baseline-bytes", "utf8");
    const expected = expectedVisualFingerprint(environment);
    const actual = structuredClone(expected);
    actual.nodeVersion = "24.0.0";
    let comparisonCalls = 0;
    const report = await finalizeCiArtifactEvidence({
      currentRoot: path.join(root, "current"),
      manifest,
      expectedFingerprint: expected,
      actualFingerprint: actual,
      scenarios: [scenarioEvidence()],
      compareScenario: async () => {
        comparisonCalls += 1;
        throw new Error("comparison must not run");
      },
    });
    expect(report.comparison).toBe("review_required");
    expect(report.status).toBe("passed");
    expect(comparisonCalls).toBe(0);
    expect(await readFile(baseline, "utf8")).toBe("baseline-bytes");
    expect(
      validateCiArtifactReport(
        JSON.parse(
          await readFile(
            path.join(root, "current", "run-report.json"),
            "utf8",
          ),
        ),
      ),
    ).toEqual(report);
  });

  it("writes a failed report and propagates artifact-mode failures", async () => {
    const root = await temporaryRoot();
    const expected = expectedVisualFingerprint(environment);
    const failure = Object.assign(new Error("semantic assertion failed"), {
      code: "SEMANTIC_FAILURE",
    });
    await expect(
      finalizeCiArtifactEvidence({
        currentRoot: path.join(root, "current"),
        manifest,
        expectedFingerprint: expected,
        actualFingerprint: structuredClone(expected),
        scenarios: [scenarioEvidence()],
        priorFailure: failure,
        compareScenario: async () => {
          throw new Error("comparison must not run after semantic failure");
        },
      }),
    ).rejects.toBe(failure);
    const report = JSON.parse(
      await readFile(path.join(root, "current", "run-report.json"), "utf8"),
    );
    expect(validateCiArtifactReport(report).status).toBe("failed");
    expect(report.failure).toEqual({
      name: "Error",
      code: "SEMANTIC_FAILURE",
      message: "semantic assertion failed",
    });
  });

  it("rejects reports that claim enforced comparison after a mismatch", () => {
    expect(() =>
      validateCiArtifactReport({
        schemaVersion: 1,
        mode: "ci-artifact",
        generatedAt: new Date().toISOString(),
        comparison: "enforced",
        status: "passed",
        manifest: {},
        fingerprint: {
          expected: {},
          actual: {},
          mismatches: [{ field: "nodeVersion" }],
        },
        scenarios: [],
        failure: null,
      }),
    ).toThrow("Enforced CI visual report cannot contain fingerprint mismatches");
  });
});

async function temporaryRoot() {
  const sandboxRoot = path.join(visualReportRoot, "unit-test-sandboxes");
  await mkdir(await resolveSafeVisualArtifactPath(sandboxRoot), {
    recursive: true,
  });
  const directory = await mkdtemp(path.join(sandboxRoot, "hub-visual-ci-"));
  temporaryDirectories.push(directory);
  return directory;
}

function scenarioEvidence() {
  return {
    id: "home",
    currentPng: "actual/home.png",
    semanticAssertions: "passed",
  };
}
