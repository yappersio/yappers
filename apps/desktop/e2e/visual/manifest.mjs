import { readFile } from "node:fs/promises";
import path from "node:path";

const SHA_PATTERN = /^[0-9a-f]{7,40}$/;
const VERSION_PATTERN = /^\d+(?:\.\d+){2,3}(?:[-+][0-9A-Za-z.-]+)?$/;
const SCENARIO_ID_PATTERN = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;
const GAP_ID_PATTERN = /^[a-z0-9]+(?:[._-][a-z0-9]+)*$/;
export class VisualManifestError extends Error {
  constructor(issues) {
    super(`Invalid visual manifest:\n- ${issues.join("\n- ")}`);
    this.name = "VisualManifestError";
    this.code = "INVALID_VISUAL_MANIFEST";
    this.issues = issues;
  }
}
export class VisualScenarioContractError extends Error {
  constructor(code, message) {
    super(message);
    this.name = "VisualScenarioContractError";
    this.code = code;
  }
}
export async function readVisualManifest(manifestPath) {
  let source;
  try {
    source = await readFile(manifestPath, "utf8");
  } catch (error) {
    throw new VisualManifestError([`manifest could not be read: ${error.message}`]);
  }

  let value;
  try {
    value = JSON.parse(source);
  } catch (error) {
    throw new VisualManifestError([`manifest is not valid JSON: ${error.message}`]);
  }
  return validateVisualManifest(value);
}
export function validateVisualManifest(value) {
  const issues = [];
  if (!isRecord(value)) {
    throw new VisualManifestError(["root must be an object"]);
  }

  exactKeys(
    value,
    [
      "schemaVersion",
      "mode",
      "sourceCommit",
      "environment",
      "comparison",
      "scenarios",
      "gaps",
    ],
    "root",
    issues,
  );
  if (value.schemaVersion !== 3) issues.push("schemaVersion must equal 3");
  if (value.mode !== "bootstrap" && value.mode !== "baseline") {
    issues.push('mode must be "bootstrap" or "baseline"');
  }
  if (typeof value.sourceCommit !== "string" || !SHA_PATTERN.test(value.sourceCommit)) {
    issues.push("sourceCommit must be a 7-40 character lowercase git SHA");
  }

  validateEnvironment(value.environment, issues);
  validateComparison(value.comparison, issues);
  validateScenarios(value.scenarios, value.mode, issues);
  validateGaps(value.gaps, issues);

  if (issues.length > 0) throw new VisualManifestError(issues);
  return value;
}
function validateGaps(value, issues) {
  if (!Array.isArray(value)) {
    issues.push("gaps must be an array");
    return;
  }
  const ids = new Set();
  value.forEach((gap, index) => {
    const label = `gaps[${index}]`;
    if (!isRecord(gap)) {
      issues.push(`${label} must be an object`);
      return;
    }
    exactKeys(
      gap,
      ["id", "status", "sourceCommit", "owner", "evidence"],
      label,
      issues,
    );
    if (typeof gap.id !== "string" || !GAP_ID_PATTERN.test(gap.id)) {
      issues.push(`${label}.id must be a lowercase dotted identifier`);
    } else if (ids.has(gap.id)) {
      issues.push(`${label}.id must be unique`);
    } else {
      ids.add(gap.id);
    }
    if (gap.status !== "open") issues.push(`${label}.status must equal "open"`);
    if (
      typeof gap.sourceCommit !== "string" ||
      !SHA_PATTERN.test(gap.sourceCommit)
    ) {
      issues.push(`${label}.sourceCommit must be a lowercase git SHA`);
    }
    nonEmptyString(gap.owner, `${label}.owner`, issues);
    if (!isRecord(gap.evidence)) {
      issues.push(`${label}.evidence must be an object`);
      return;
    }
    if (gap.evidence.kind === "overflow") {
      validateOverflowGapEvidence(gap.evidence, `${label}.evidence`, issues);
    } else if (gap.evidence.kind === "unavailable-control") {
      exactKeys(
        gap.evidence,
        ["kind", "mechanism", "limitation"],
        `${label}.evidence`,
        issues,
      );
      nonEmptyString(
        gap.evidence.mechanism,
        `${label}.evidence.mechanism`,
        issues,
      );
      nonEmptyString(
        gap.evidence.limitation,
        `${label}.evidence.limitation`,
        issues,
      );
    } else {
      issues.push(
        `${label}.evidence.kind must be "overflow" or "unavailable-control"`,
      );
    }
  });
}
function validateOverflowGapEvidence(value, label, issues) {
  exactKeys(
    value,
    ["kind", "selector", "viewport", "clientWidth", "scrollWidth"],
    label,
    issues,
  );
  nonEmptyString(value.selector, `${label}.selector`, issues);
  if (!isRecord(value.viewport)) {
    issues.push(`${label}.viewport must be an object`);
  } else {
    exactKeys(value.viewport, ["width", "height"], `${label}.viewport`, issues);
    for (const dimension of ["width", "height"]) {
      if (
        !Number.isInteger(value.viewport[dimension]) ||
        value.viewport[dimension] <= 0
      ) {
        issues.push(`${label}.viewport.${dimension} must be a positive integer`);
      }
    }
  }
  if (!Number.isInteger(value.clientWidth) || value.clientWidth <= 0) {
    issues.push(`${label}.clientWidth must be a positive integer`);
  }
  if (
    !Number.isInteger(value.scrollWidth) ||
    value.scrollWidth <= value.clientWidth
  ) {
    issues.push(
      `${label}.scrollWidth must be an integer greater than clientWidth`,
    );
  }
}
function validateEnvironment(value, issues) {
  if (!isRecord(value)) {
    issues.push("environment must be an object");
    return;
  }
  exactKeys(
    value,
    [
      "os",
      "nodeVersion",
      "playwrightCoreVersion",
      "chromium",
      "headless",
      "deviceScaleFactor",
      "locale",
      "timezoneId",
      "fonts",
    ],
    "environment",
    issues,
  );

  if (!isRecord(value.os)) {
    issues.push("environment.os must be an object");
  } else {
    exactKeys(value.os, ["platform", "architecture", "contract"], "environment.os", issues);
    nonEmptyString(value.os.platform, "environment.os.platform", issues);
    nonEmptyString(value.os.architecture, "environment.os.architecture", issues);
    nonEmptyString(value.os.contract, "environment.os.contract", issues);
  }
  semanticVersion(value.nodeVersion, "environment.nodeVersion", issues);
  semanticVersion(value.playwrightCoreVersion, "environment.playwrightCoreVersion", issues);
  if (!isRecord(value.chromium)) {
    issues.push("environment.chromium must be an object");
  } else {
    exactKeys(value.chromium, ["revision", "version"], "environment.chromium", issues);
    nonEmptyString(value.chromium.revision, "environment.chromium.revision", issues);
    semanticVersion(value.chromium.version, "environment.chromium.version", issues);
  }
  if (value.headless !== true) issues.push("environment.headless must equal true");
  if (!Number.isFinite(value.deviceScaleFactor) || value.deviceScaleFactor <= 0) {
    issues.push("environment.deviceScaleFactor must be a positive number");
  }
  nonEmptyString(value.locale, "environment.locale", issues);
  nonEmptyString(value.timezoneId, "environment.timezoneId", issues);
  if (
    !Array.isArray(value.fonts) ||
    value.fonts.length === 0 ||
    value.fonts.some((font) => typeof font !== "string" || font.trim() === "")
  ) {
    issues.push("environment.fonts must be a non-empty array of font names");
  } else if (new Set(value.fonts).size !== value.fonts.length) {
    issues.push("environment.fonts must contain unique values");
  }
}
function validateComparison(value, issues) {
  if (!isRecord(value)) {
    issues.push("comparison must be an object");
    return;
  }
  exactKeys(
    value,
    ["maxDifferingPixels", "maxChannelDelta"],
    "comparison",
    issues,
  );
  if (!Number.isInteger(value.maxDifferingPixels) || value.maxDifferingPixels < 0) {
    issues.push("comparison.maxDifferingPixels must be a non-negative integer");
  }
  if (
    !Number.isInteger(value.maxChannelDelta) ||
    value.maxChannelDelta < 0 ||
    value.maxChannelDelta > 255
  ) {
    issues.push("comparison.maxChannelDelta must be an integer from 0 to 255");
  }
}
function validateScenarios(value, mode, issues) {
  if (!Array.isArray(value)) {
    issues.push("scenarios must be an array");
    return;
  }
  if (value.length === 0 && mode !== "bootstrap") {
    issues.push('scenarios may be empty only when mode is "bootstrap"');
  }

  const ids = new Set();
  const baselines = new Set();
  value.forEach((scenario, index) => {
    const label = `scenarios[${index}]`;
    if (!isRecord(scenario)) {
      issues.push(`${label} must be an object`);
      return;
    }
    exactKeys(
      scenario,
      [
        "id",
        "baselinePath",
        "fixture",
        "route",
        "viewport",
        "colorScheme",
        "density",
        "reducedMotion",
        "reducedTransparency",
        "forcedColors",
        "zoom",
        "visualScale",
        "longText",
      ],
      label,
      issues,
    );
    if (typeof scenario.id !== "string" || !SCENARIO_ID_PATTERN.test(scenario.id)) {
      issues.push(`${label}.id must be a lowercase kebab-case identifier`);
    } else if (ids.has(scenario.id)) {
      issues.push(`${label}.id must be unique`);
    } else {
      ids.add(scenario.id);
    }
    if (!isSafeBaselinePath(scenario.baselinePath)) {
      issues.push(
        `${label}.baselinePath must be a .png beneath baselines/ without traversal`,
      );
    } else if (baselines.has(scenario.baselinePath)) {
      issues.push(`${label}.baselinePath must be unique`);
    } else {
      baselines.add(scenario.baselinePath);
    }
    nonEmptyString(scenario.fixture, `${label}.fixture`, issues);
    if (
      typeof scenario.route !== "string" ||
      !scenario.route.startsWith("/") ||
      scenario.route.startsWith("//")
    ) {
      issues.push(`${label}.route must be an absolute application path`);
    }
    if (!isRecord(scenario.viewport)) {
      issues.push(`${label}.viewport must be an object`);
    } else {
      exactKeys(scenario.viewport, ["width", "height"], `${label}.viewport`, issues);
      for (const dimension of ["width", "height"]) {
        if (
          !Number.isInteger(scenario.viewport[dimension]) ||
          scenario.viewport[dimension] < 320 ||
          scenario.viewport[dimension] > 4096
        ) {
          issues.push(`${label}.viewport.${dimension} must be an integer from 320 to 4096`);
        }
      }
    }
    if (!["light", "dark"].includes(scenario.colorScheme)) {
      issues.push(`${label}.colorScheme must be "light" or "dark"`);
    }
    if (!["comfortable", "compact"].includes(scenario.density)) {
      issues.push(`${label}.density must be "comfortable" or "compact"`);
    }
    if (typeof scenario.reducedMotion !== "boolean") {
      issues.push(`${label}.reducedMotion must be a boolean`);
    }
    if (typeof scenario.reducedTransparency !== "boolean") {
      issues.push(`${label}.reducedTransparency must be a boolean`);
    }
    if (typeof scenario.forcedColors !== "boolean") {
      issues.push(`${label}.forcedColors must be a boolean`);
    }
    if (scenario.zoom !== 100) {
      issues.push(
        `${label}.zoom must equal 100 because this lane cannot control browser zoom`,
      );
    }
    if (!["none", "css-root-200"].includes(scenario.visualScale)) {
      issues.push(`${label}.visualScale must be "none" or "css-root-200"`);
    }
    if (
      scenario.visualScale === "css-root-200" &&
      (!scenario.id.includes("css-root-zoom-200") ||
        !scenario.baselinePath.includes("css-root-zoom-200"))
    ) {
      issues.push(
        `${label} css-root-200 must be explicit in its id and baselinePath`,
      );
    }
    if (typeof scenario.longText !== "boolean") {
      issues.push(`${label}.longText must be a boolean`);
    }
  });
}

export function resolveDeclaredBaselinePath(visualDir, baselinePath) {
  if (!isSafeBaselinePath(baselinePath)) {
    throw new VisualManifestError([
      "baselinePath must be a .png beneath baselines/ without traversal",
    ]);
  }
  const baselineRoot = path.resolve(visualDir, "baselines");
  const resolved = path.resolve(visualDir, baselinePath);
  if (
    resolved === baselineRoot ||
    !resolved.startsWith(`${baselineRoot}${path.sep}`)
  ) {
    throw new VisualManifestError([
      "baselinePath resolved outside the visual baselines directory",
    ]);
  }
  return resolved;
}
export function resolveRegisteredVisualFixture(registry, fixture) {
  if (
    !isRecord(registry) ||
    typeof fixture !== "string" ||
    !Object.hasOwn(registry, fixture)
  ) {
    throw new VisualScenarioContractError(
      "UNREGISTERED_VISUAL_FIXTURE",
      `visual fixture is not registered: ${String(fixture)}`,
    );
  }
  return registry[fixture];
}
export function assertDeclaredVisualRoute(declaredRoute, actualRoute) {
  if (declaredRoute !== actualRoute) {
    throw new VisualScenarioContractError(
      "VISUAL_ROUTE_MISMATCH",
      `visual route mismatch: declared ${declaredRoute}, rendered ${actualRoute}`,
    );
  }
}
function exactKeys(value, allowed, label, issues) {
  const allowedSet = new Set(allowed);
  for (const key of Object.keys(value)) {
    if (!allowedSet.has(key)) issues.push(`${label}.${key} is not supported`);
  }
  for (const key of allowed) {
    if (!(key in value)) issues.push(`${label}.${key} is required`);
  }
}
function semanticVersion(value, label, issues) {
  if (typeof value !== "string" || !VERSION_PATTERN.test(value)) {
    issues.push(`${label} must be a semantic version`);
  }
}
function nonEmptyString(value, label, issues) {
  if (typeof value !== "string" || value.trim() === "") {
    issues.push(`${label} must be a non-empty string`);
  }
}
function isSafeBaselinePath(value) {
  return (
    typeof value === "string" &&
    value.startsWith("baselines/") &&
    value.endsWith(".png") &&
    !value.startsWith("/") &&
    !value.startsWith("\\") &&
    !value.includes("..") &&
    !value.includes("\\") &&
    !/^[A-Za-z]:/.test(value)
  );
}
function isRecord(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
