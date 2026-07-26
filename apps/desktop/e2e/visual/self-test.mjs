import assert from "node:assert/strict";
import { access, mkdir } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  comparePngFiles,
  launchBundledChromium,
  VisualComparisonError,
} from "./compare.mjs";
import {
  readVisualManifest,
  validateVisualManifest,
  VisualManifestError,
} from "./manifest.mjs";
import {
  removeSafeVisualArtifactTree,
  resolveSafeVisualArtifactPath,
  visualReportRoot,
} from "./artifact-paths.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const requestedReportDir =
  process.env.HUB_VISUAL_SELF_TEST_REPORT_DIR === undefined
    ? path.join(visualReportRoot, "self-test")
    : path.resolve(process.env.HUB_VISUAL_SELF_TEST_REPORT_DIR);
const reportDir = await resolveSafeVisualArtifactPath(requestedReportDir);
const fixtureDir = path.join(reportDir, "self-test-fixtures");
const manifestPath = path.join(here, "visual-baseline-manifest.json");
const strictThresholds = { maxDifferingPixels: 0, maxChannelDelta: 0 };
await removeSafeVisualArtifactTree(reportDir);
await mkdir(await resolveSafeVisualArtifactPath(fixtureDir), {
  recursive: true,
});
const manifest = await readVisualManifest(manifestPath);
assert.equal(manifest.mode, "baseline");
assert.ok(manifest.scenarios.length > 0);
exerciseInvalidManifests(manifest);
const { browser, metadata } = await launchBundledChromium();
try {
  const expectedPath = path.join(fixtureDir, "expected.png");
  const identicalPath = path.join(fixtureDir, "identical.png");
  const displacedPath = path.join(fixtureDir, "displaced.png");
  const wrongSizePath = path.join(fixtureDir, "wrong-size.png");
  await Promise.all([
    renderFixture(browser, expectedPath, { width: 96, boxX: 20 }),
    renderFixture(browser, identicalPath, { width: 96, boxX: 20 }),
    renderFixture(browser, displacedPath, { width: 96, boxX: 28 }),
    renderFixture(browser, wrongSizePath, { width: 104, boxX: 20 }),
  ]);

  const identical = await comparePngFiles({
    browser,
    expectedPath,
    actualPath: identicalPath,
    reportDir,
    reportName: "identical",
    thresholds: strictThresholds,
  });
  assert.equal(identical.pass, true);
  assert.equal(identical.differingPixels, 0);
  assert.equal(identical.maxChannelDelta, 0);

  const displaced = await comparePngFiles({
    browser,
    expectedPath,
    actualPath: displacedPath,
    reportDir,
    reportName: "eight-pixel-displacement",
    thresholds: strictThresholds,
  });
  assert.equal(displaced.pass, false);
  assert.equal(displaced.code, "PIXEL_MISMATCH");
  assert.ok(displaced.differingPixels > 0);
  assert.ok(displaced.maxChannelDelta > 0);
  await Promise.all([
    access(path.join(reportDir, "eight-pixel-displacement", "expected.png")),
    access(path.join(reportDir, "eight-pixel-displacement", "actual.png")),
    access(path.join(reportDir, "eight-pixel-displacement", "diff.png")),
    access(path.join(reportDir, "eight-pixel-displacement", "comparison.json")),
  ]);

  await assertComparisonError(
    () =>
      comparePngFiles({
        browser,
        expectedPath: path.join(fixtureDir, "missing.png"),
        actualPath: identicalPath,
        reportDir,
        reportName: "missing-baseline",
        thresholds: strictThresholds,
      }),
    "MISSING_BASELINE",
  );
  await assertComparisonError(
    () =>
      comparePngFiles({
        browser,
        expectedPath,
        actualPath: wrongSizePath,
        reportDir,
        reportName: "dimension-mismatch",
        thresholds: strictThresholds,
      }),
    "DIMENSION_MISMATCH",
  );
  await access(path.join(reportDir, "dimension-mismatch", "comparison.json"));

  process.stdout.write(
    [
      "Visual comparison self-test passed.",
      `playwright-core ${metadata.playwrightCoreVersion}`,
      `Chromium ${metadata.browserVersion} (revision ${metadata.revision})`,
      `report: ${reportDir}`,
      "",
    ].join("\n"),
  );
} finally {
  await browser.close();
}
async function renderFixture(browser, outputPath, { width, boxX }) {
  const context = await browser.newContext({
    viewport: { width, height: 64 },
    deviceScaleFactor: 1,
  });
  const page = await context.newPage();
  try {
    await page.setContent(`
      <style>
        html, body { margin: 0; width: 100%; height: 100%; background: rgb(8, 16, 24); }
        div { position: absolute; left: ${boxX}px; top: 16px; width: 24px; height: 24px;
          background: rgb(54, 211, 153); }
      </style>
      <div></div>
    `);
    await page.screenshot({ path: outputPath });
  } finally {
    await context.close();
  }
}
function exerciseInvalidManifests(manifest) {
  const nonBootstrap = structuredClone(manifest);
  nonBootstrap.mode = "baseline";
  nonBootstrap.scenarios = [];
  assert.throws(() => validateVisualManifest(nonBootstrap), (error) =>
    error instanceof VisualManifestError &&
    error.issues.includes('scenarios may be empty only when mode is "bootstrap"'),
  );
  const duplicate = structuredClone(manifest);
  duplicate.mode = "baseline";
  duplicate.scenarios = [
    structuredClone(manifest.scenarios[0]),
    structuredClone(manifest.scenarios[0]),
  ];
  assert.throws(
    () => validateVisualManifest(duplicate),
    (error) =>
      error instanceof VisualManifestError &&
      error.issues.some((issue) => issue.includes(".id must be unique")) &&
      error.issues.some((issue) => issue.includes(".baselinePath must be unique")),
  );
}
async function assertComparisonError(action, expectedCode) {
  await assert.rejects(
    action,
    (error) => error instanceof VisualComparisonError && error.code === expectedCode,
  );
}
