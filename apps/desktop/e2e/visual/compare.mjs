import { readFileSync } from "node:fs";
import { access, copyFile, mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { createRequire } from "node:module";
import { chromium } from "playwright-core";
import { resolveSafeVisualArtifactPath } from "./artifact-paths.mjs";

const require = createRequire(import.meta.url);
const playwrightPackage = require("playwright-core/package.json");
const playwrightRoot = path.dirname(require.resolve("playwright-core"));
const browserCatalog = JSON.parse(
  readFileSync(path.join(playwrightRoot, "browsers.json"), "utf8"),
);
export class VisualComparisonError extends Error {
  constructor(code, message, details = {}) {
    super(message);
    this.name = "VisualComparisonError";
    this.code = code;
    this.details = details;
  }
}
export function bundledChromiumMetadata() {
  const entry = browserCatalog.browsers.find((browser) => browser.name === "chromium");
  if (!entry) {
    throw new VisualComparisonError(
      "BROWSER_METADATA_MISSING",
      "playwright-core browsers.json has no bundled Chromium entry",
    );
  }
  return {
    playwrightCoreVersion: playwrightPackage.version,
    revision: entry.revision,
    browserVersion: entry.browserVersion,
    executablePath: chromium.executablePath(),
  };
}
export async function launchBundledChromium() {
  const metadata = bundledChromiumMetadata();
  try {
    await access(metadata.executablePath);
  } catch {
    throw new VisualComparisonError(
      "BROWSER_NOT_INSTALLED",
      [
        `Playwright Chromium revision ${metadata.revision} is not installed at`,
        metadata.executablePath,
        "Install the package-owned browser with: npx playwright-core install chromium",
      ].join("\n"),
      metadata,
    );
  }

  const browser = await chromium.launch({
    executablePath: metadata.executablePath,
    headless: true,
  });
  const actualVersion = await browser.version();
  if (actualVersion !== metadata.browserVersion) {
    await browser.close();
    throw new VisualComparisonError(
      "BROWSER_VERSION_MISMATCH",
      `Bundled Chromium version ${actualVersion} does not match package metadata ${metadata.browserVersion}`,
      { ...metadata, actualVersion },
    );
  }
  return { browser, metadata };
}
export async function comparePngFiles({
  browser,
  expectedPath,
  actualPath,
  reportDir,
  reportName,
  thresholds,
}) {
  validateReportName(reportName);
  await assertReadablePng(expectedPath, "MISSING_BASELINE", "baseline");
  await assertReadablePng(actualPath, "MISSING_ACTUAL", "actual");
  validateThresholds(thresholds);

  const scenarioDir = path.join(reportDir, reportName);
  await mkdir(await resolveSafeVisualArtifactPath(scenarioDir), {
    recursive: true,
  });
  const expectedArtifact = path.join(scenarioDir, "expected.png");
  const actualArtifact = path.join(scenarioDir, "actual.png");
  const diffArtifact = path.join(scenarioDir, "diff.png");
  const metadataArtifact = path.join(scenarioDir, "comparison.json");
  await Promise.all([
    copyFile(expectedPath, expectedArtifact),
    copyFile(actualPath, actualArtifact),
  ]);
  const [expected, actual] = await Promise.all([
    readFile(expectedPath),
    readFile(actualPath),
  ]);
  const context = await browser.newContext();
  const page = await context.newPage();
  try {
    await page.setContent('<canvas id="diff" aria-label="Visual difference"></canvas>');
    const metrics = await page.evaluate(
      async ({ expectedUrl, actualUrl }) => {
        const decode = async (url) => {
          const image = new Image();
          image.src = url;
          await image.decode();
          const canvas = document.createElement("canvas");
          canvas.width = image.naturalWidth;
          canvas.height = image.naturalHeight;
          const context = canvas.getContext("2d", { willReadFrequently: true });
          if (!context) throw new Error("2D canvas context unavailable");
          context.drawImage(image, 0, 0);
          return {
            width: canvas.width,
            height: canvas.height,
            data: context.getImageData(0, 0, canvas.width, canvas.height).data,
          };
        };

        const expectedImage = await decode(expectedUrl);
        const actualImage = await decode(actualUrl);
        if (
          expectedImage.width !== actualImage.width ||
          expectedImage.height !== actualImage.height
        ) {
          return {
            dimensionMismatch: true,
            expectedSize: [expectedImage.width, expectedImage.height],
            actualSize: [actualImage.width, actualImage.height],
          };
        }

        const canvas = document.querySelector("#diff");
        canvas.width = expectedImage.width;
        canvas.height = expectedImage.height;
        const context = canvas.getContext("2d");
        const output = context.createImageData(canvas.width, canvas.height);
        let differingPixels = 0;
        let maxChannelDelta = 0;
        for (let index = 0; index < expectedImage.data.length; index += 4) {
          let pixelDelta = 0;
          for (let channel = 0; channel < 4; channel += 1) {
            pixelDelta = Math.max(
              pixelDelta,
              Math.abs(expectedImage.data[index + channel] - actualImage.data[index + channel]),
            );
          }
          maxChannelDelta = Math.max(maxChannelDelta, pixelDelta);
          if (pixelDelta > 0) {
            differingPixels += 1;
            output.data.set([255, 0, 128, 255], index);
          } else {
            output.data.set(
              [
                Math.round(expectedImage.data[index] * 0.18),
                Math.round(expectedImage.data[index + 1] * 0.18),
                Math.round(expectedImage.data[index + 2] * 0.18),
                255,
              ],
              index,
            );
          }
        }
        context.putImageData(output, 0, 0);
        return {
          dimensionMismatch: false,
          expectedSize: [expectedImage.width, expectedImage.height],
          actualSize: [actualImage.width, actualImage.height],
          differingPixels,
          maxChannelDelta,
        };
      },
      {
        expectedUrl: `data:image/png;base64,${expected.toString("base64")}`,
        actualUrl: `data:image/png;base64,${actual.toString("base64")}`,
      },
    );

    if (metrics.dimensionMismatch) {
      const result = { pass: false, code: "DIMENSION_MISMATCH", ...metrics };
      await writeJson(metadataArtifact, result);
      throw new VisualComparisonError(
        "DIMENSION_MISMATCH",
        `PNG dimensions differ: expected ${metrics.expectedSize.join("x")}, actual ${metrics.actualSize.join("x")}`,
        result,
      );
    }

    await page.locator("#diff").screenshot({ path: diffArtifact });
    const pass =
      metrics.differingPixels <= thresholds.maxDifferingPixels &&
      metrics.maxChannelDelta <= thresholds.maxChannelDelta;
    const result = {
      pass,
      code: pass ? "MATCH" : "PIXEL_MISMATCH",
      thresholds,
      ...metrics,
      artifacts: {
        expected: expectedArtifact,
        actual: actualArtifact,
        diff: diffArtifact,
      },
    };
    await writeJson(metadataArtifact, result);
    return result;
  } finally {
    await context.close();
  }
}
async function assertReadablePng(filePath, code, label) {
  if (typeof filePath !== "string" || path.extname(filePath).toLowerCase() !== ".png") {
    throw new VisualComparisonError(code, `${label} must be a readable .png file`);
  }
  try {
    await access(filePath);
  } catch {
    throw new VisualComparisonError(code, `${label} PNG does not exist: ${filePath}`);
  }
}
function validateReportName(value) {
  if (typeof value !== "string" || !/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(value)) {
    throw new VisualComparisonError(
      "INVALID_REPORT_NAME",
      "reportName must be a lowercase kebab-case identifier",
    );
  }
}
function validateThresholds(value) {
  if (
    typeof value !== "object" ||
    value === null ||
    !Number.isInteger(value.maxDifferingPixels) ||
    value.maxDifferingPixels < 0 ||
    !Number.isInteger(value.maxChannelDelta) ||
    value.maxChannelDelta < 0 ||
    value.maxChannelDelta > 255
  ) {
    throw new VisualComparisonError("INVALID_THRESHOLDS", "comparison thresholds are invalid");
  }
}
async function writeJson(filePath, value) {
  await writeFile(
    await resolveSafeVisualArtifactPath(filePath),
    `${JSON.stringify(value, null, 2)}\n`,
    "utf8",
  );
}
