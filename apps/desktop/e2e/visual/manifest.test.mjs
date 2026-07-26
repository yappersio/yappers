import { describe, expect, it } from "vitest";
import {
  validateVisualManifest,
  VisualManifestError,
} from "./manifest.mjs";
const validManifest = {
  schemaVersion: 1,
  mode: "baseline",
  sourceCommit: "8b3c441",
  environment: {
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
  },
  comparison: { maxDifferingPixels: 0, maxChannelDelta: 0 },
  scenarios: [
    { id: "home-desktop", baselinePath: "baselines/home-desktop.png" },
  ],
};
describe("visual baseline manifest", () => {
  it("accepts a complete baseline contract", () => {
    expect(validateVisualManifest(validManifest)).toBe(validManifest);
  });

  it("permits an empty scenario list only for bootstrap mode", () => {
    const bootstrap = structuredClone(validManifest);
    bootstrap.mode = "bootstrap";
    bootstrap.scenarios = [];
    expect(validateVisualManifest(bootstrap)).toBe(bootstrap);
    const baseline = structuredClone(bootstrap);
    baseline.mode = "baseline";
    expect(() => validateVisualManifest(baseline)).toThrow(VisualManifestError);
  });

  it("rejects duplicate scenario ids and baseline paths", () => {
    const duplicate = structuredClone(validManifest);
    duplicate.scenarios.push(structuredClone(duplicate.scenarios[0]));
    expect(() => validateVisualManifest(duplicate)).toThrowError(
      expect.objectContaining({
        issues: expect.arrayContaining([
          "scenarios[1].id must be unique",
          "scenarios[1].baselinePath must be unique",
        ]),
      }),
    );
  });

  it("rejects traversal and unknown fields", () => {
    const invalid = structuredClone(validManifest);
    invalid.scenarios[0].baselinePath = "../secret.png";
    invalid.environment.fallbackBrowser = "edge";
    expect(() => validateVisualManifest(invalid)).toThrowError(
      expect.objectContaining({
        issues: expect.arrayContaining([
          "environment.fallbackBrowser is not supported",
          "scenarios[0].baselinePath must be a relative .png path without traversal",
        ]),
      }),
    );
  });
});
