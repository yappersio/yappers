import { readFile } from "node:fs/promises";

const SHA_PATTERN = /^[0-9a-f]{7,40}$/;
const VERSION_PATTERN = /^\d+(?:\.\d+){2,3}(?:[-+][0-9A-Za-z.-]+)?$/;
const SCENARIO_ID_PATTERN = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;
export class VisualManifestError extends Error {
  constructor(issues) {
    super(`Invalid visual manifest:\n- ${issues.join("\n- ")}`);
    this.name = "VisualManifestError";
    this.code = "INVALID_VISUAL_MANIFEST";
    this.issues = issues;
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
    ],
    "root",
    issues,
  );
  if (value.schemaVersion !== 1) issues.push("schemaVersion must equal 1");
  if (value.mode !== "bootstrap" && value.mode !== "baseline") {
    issues.push('mode must be "bootstrap" or "baseline"');
  }
  if (typeof value.sourceCommit !== "string" || !SHA_PATTERN.test(value.sourceCommit)) {
    issues.push("sourceCommit must be a 7-40 character lowercase git SHA");
  }

  validateEnvironment(value.environment, issues);
  validateComparison(value.comparison, issues);
  validateScenarios(value.scenarios, value.mode, issues);

  if (issues.length > 0) throw new VisualManifestError(issues);
  return value;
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
    exactKeys(scenario, ["id", "baselinePath"], label, issues);
    if (typeof scenario.id !== "string" || !SCENARIO_ID_PATTERN.test(scenario.id)) {
      issues.push(`${label}.id must be a lowercase kebab-case identifier`);
    } else if (ids.has(scenario.id)) {
      issues.push(`${label}.id must be unique`);
    } else {
      ids.add(scenario.id);
    }
    if (!isSafeBaselinePath(scenario.baselinePath)) {
      issues.push(`${label}.baselinePath must be a relative .png path without traversal`);
    } else if (baselines.has(scenario.baselinePath)) {
      issues.push(`${label}.baselinePath must be unique`);
    } else {
      baselines.add(scenario.baselinePath);
    }
  });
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
    value.endsWith(".png") &&
    !value.startsWith("/") &&
    !value.startsWith("\\") &&
    !value.includes("..") &&
    !/^[A-Za-z]:/.test(value)
  );
}
function isRecord(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
