import { describe, expect, it } from "vitest";
import {
  assertDeclaredVisualRoute,
  readVisualManifest,
  resolveDeclaredBaselinePath,
  resolveRegisteredVisualFixture,
  validateVisualManifest,
  VisualManifestError,
  VisualScenarioContractError,
} from "./manifest.mjs";
const b2aScenarioIds = [
  "settings-root",
  "settings-appearance",
  "activity-empty",
  "activity-populated",
  "activity-detail-open",
  "messages-classic-empty",
];
const validManifest = {
  schemaVersion: 2,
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
    {
      id: "home-desktop",
      baselinePath: "baselines/home-desktop.png",
      fixture: "ready-with-attention",
      route: "/",
      viewport: { width: 1280, height: 800 },
      colorMode: "dark",
      reducedMotion: true,
    },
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
          "scenarios[0].baselinePath must be a .png beneath baselines/ without traversal",
        ]),
      }),
    );
  });

  it("resolves only declared paths beneath the baseline directory", () => {
    expect(
      resolveDeclaredBaselinePath(
        "C:\\repo\\apps\\desktop\\e2e\\visual",
        "baselines/home-desktop.png",
      ),
    ).toBe(
      "C:\\repo\\apps\\desktop\\e2e\\visual\\baselines\\home-desktop.png",
    );
    for (const unsafe of [
      "../secret.png",
      "home.png",
      "baselines\\home.png",
      "baselines/../secret.png",
      "C:/secret.png",
    ]) {
      expect(() =>
        resolveDeclaredBaselinePath(
          "C:\\repo\\apps\\desktop\\e2e\\visual",
          unsafe,
        ),
      ).toThrow(VisualManifestError);
    }
  });

  it("rejects incomplete scenario environment metadata", () => {
    const invalid = structuredClone(validManifest);
    invalid.scenarios[0].viewport.width = 200;
    invalid.scenarios[0].route = "messages";
    invalid.scenarios[0].reducedMotion = false;
    expect(() => validateVisualManifest(invalid)).toThrowError(
      expect.objectContaining({
        issues: expect.arrayContaining([
          "scenarios[0].route must be an absolute application path",
          "scenarios[0].viewport.width must be an integer from 320 to 4096",
          "scenarios[0].reducedMotion must equal true",
        ]),
      }),
    );
  });

  it("rejects an unregistered fixture before rendering", () => {
    const registry = {
      "ready-with-attention": { routeOwner: "product-router" },
    };
    expect(() =>
      resolveRegisteredVisualFixture(registry, "missing-fixture"),
    ).toThrowError(
      expect.objectContaining({
        code: "UNREGISTERED_VISUAL_FIXTURE",
      }),
    );
    expect(
      resolveRegisteredVisualFixture(registry, "ready-with-attention"),
    ).toBe(registry["ready-with-attention"]);
  });

  it("rejects a rendered route that differs from the manifest", () => {
    expect(() =>
      assertDeclaredVisualRoute("/people", "/home"),
    ).toThrowError(
      expect.objectContaining({
        code: "VISUAL_ROUTE_MISMATCH",
      }),
    );
    expect(() =>
      assertDeclaredVisualRoute("/people", "/people"),
    ).not.toThrow();
    expect(
      new VisualScenarioContractError("TEST", "test").code,
    ).toBe("TEST");
  });

  it("declares the bounded Settings, Activity, and empty Messages matrix", async () => {
    const manifest = await readVisualManifest(
      new URL("./visual-baseline-manifest.json", import.meta.url),
    );
    const scenarios = new Map(
      manifest.scenarios.map((scenario) => [scenario.id, scenario]),
    );
    expect(
      b2aScenarioIds.map((id) => scenarios.get(id)?.route),
    ).toEqual([
      "/settings/general",
      "/settings/appearance",
      "/activity",
      "/activity",
      "/activity",
      `/messages/classic/${"b".repeat(64)}`,
    ]);
    expect(
      b2aScenarioIds.every((id) =>
        scenarios.get(id)?.baselinePath.startsWith("baselines/"),
      ),
    ).toBe(true);
  });
});
