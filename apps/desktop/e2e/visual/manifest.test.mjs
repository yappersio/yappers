import path from "node:path";
import { fileURLToPath } from "node:url";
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
const b2bScenarioRoutes = new Map([
  ["home-ready-calm", "/home"],
  ["people-accepted-row-focused", "/people"],
  [
    "messages-canvas-four-panels",
    "/messages/canvases/canvas-00000000-0000-4000-8000-000000000001",
  ],
  [
    "messages-canvas-sixteen-panels",
    "/messages/canvases/canvas-00000000-0000-4000-8000-000000000001",
  ],
  ["utility-friend-request-modal", "/people"],
  ["utility-network-activity-inspector", "/home"],
  ["utility-profile-refresh-feedback", "/home"],
]);
const b2c1ScenarioContracts = new Map([
  ["home-compact-640x800", ["/home", 640, 800]],
  [
    "messages-classic-populated-compact-640x800",
    [`/messages/classic/${"b".repeat(64)}`, 640, 800],
  ],
  ["utility-friend-request-modal-compact", ["/people", 390, 844]],
  ["utility-network-activity-sheet-compact", ["/home", 390, 844]],
]);
const b2c2ScenarioContracts = new Map([
  [
    "home-light-compact-density",
    {
      route: "/home",
      colorScheme: "light",
      density: "compact",
    },
  ],
  [
    "onboarding-welcome-reduced-motion",
    {
      route: "/",
      reducedMotion: true,
    },
  ],
  [
    "utility-network-activity-reduced-transparency",
    {
      route: "/home",
      reducedTransparency: true,
    },
  ],
  [
    "settings-general-forced-colors",
    {
      route: "/settings/general",
      forcedColors: true,
    },
  ],
  [
    "settings-appearance-css-root-zoom-200",
    {
      route: "/settings/appearance",
      zoom: 100,
      visualScale: "css-root-200",
    },
  ],
]);
const validManifest = {
  schemaVersion: 3,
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
  gaps: [],
  scenarios: [
    {
      id: "home-desktop",
      baselinePath: "baselines/home-desktop.png",
      fixture: "ready-with-attention",
      route: "/",
      viewport: { width: 1280, height: 800 },
      colorScheme: "dark",
      density: "comfortable",
      reducedMotion: true,
      reducedTransparency: false,
      forcedColors: false,
      zoom: 100,
      visualScale: "none",
      longText: false,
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
    const visualDir = path.dirname(fileURLToPath(import.meta.url));
    expect(
      resolveDeclaredBaselinePath(
        visualDir,
        "baselines/home-desktop.png",
      ),
    ).toBe(path.join(visualDir, "baselines", "home-desktop.png"));
    for (const unsafe of [
      "../secret.png",
      "home.png",
      "baselines\\home.png",
      "baselines/../secret.png",
      "C:/secret.png",
    ]) {
      expect(() =>
        resolveDeclaredBaselinePath(visualDir, unsafe),
      ).toThrow(VisualManifestError);
    }
  });

  it("rejects incomplete scenario environment metadata", () => {
    const invalid = structuredClone(validManifest);
    invalid.scenarios[0].viewport.width = 200;
    invalid.scenarios[0].route = "messages";
    invalid.scenarios[0].reducedMotion = "sometimes";
    expect(() => validateVisualManifest(invalid)).toThrowError(
      expect.objectContaining({
        issues: expect.arrayContaining([
          "scenarios[0].route must be an absolute application path",
          "scenarios[0].viewport.width must be an integer from 320 to 4096",
          "scenarios[0].reducedMotion must be a boolean",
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

  it("declares the bounded calm, Canvas, and utility matrix", async () => {
    const manifest = await readVisualManifest(
      new URL("./visual-baseline-manifest.json", import.meta.url),
    );
    const scenarios = new Map(
      manifest.scenarios.map((scenario) => [scenario.id, scenario]),
    );
    expect(
      [...b2bScenarioRoutes].map(([id, route]) => [
        id,
        scenarios.get(id)?.route,
        route,
      ]),
    ).toEqual(
      [...b2bScenarioRoutes].map(([id, route]) => [id, route, route]),
    );
    expect(
      [...b2bScenarioRoutes.keys()].every(
        (id) =>
          scenarios.get(id)?.viewport.width === 1280 &&
          scenarios.get(id)?.viewport.height === 800 &&
          scenarios.get(id)?.baselinePath === `baselines/${id}.png`,
      ),
    ).toBe(true);
  });

  it("declares exactly four compact shell and utility contracts", async () => {
    const manifest = await readVisualManifest(
      new URL("./visual-baseline-manifest.json", import.meta.url),
    );
    const scenarios = new Map(
      manifest.scenarios.map((scenario) => [scenario.id, scenario]),
    );
    expect(
      [...b2c1ScenarioContracts].map(([id, [route, width, height]]) => ({
        id,
        route: scenarios.get(id)?.route,
        width: scenarios.get(id)?.viewport.width,
        height: scenarios.get(id)?.viewport.height,
        baselinePath: scenarios.get(id)?.baselinePath,
      })),
    ).toEqual(
      [...b2c1ScenarioContracts].map(([id, [route, width, height]]) => ({
        id,
        route,
        width,
        height,
        baselinePath: `baselines/${id}.png`,
      })),
    );
  });

  it("declares exactly five supported accessibility and preference contracts", async () => {
    const manifest = await readVisualManifest(
      new URL("./visual-baseline-manifest.json", import.meta.url),
    );
    const scenarios = new Map(
      manifest.scenarios.map((scenario) => [scenario.id, scenario]),
    );
    expect(
      [...b2c2ScenarioContracts].map(([id, expected]) => ({
        id,
        ...Object.fromEntries(
          Object.keys(expected).map((key) => [
            key,
            scenarios.get(id)?.[key],
          ]),
        ),
        baselinePath: scenarios.get(id)?.baselinePath,
      })),
    ).toEqual(
      [...b2c2ScenarioContracts].map(([id, expected]) => ({
        id,
        ...expected,
        baselinePath: `baselines/${id}.png`,
      })),
    );
    expect(
      manifest.scenarios.filter((scenario) =>
        b2c2ScenarioContracts.has(scenario.id),
      ),
    ).toHaveLength(5);
  });

  it("records the unsupported People long-text mode without a baseline path", async () => {
    const manifest = await readVisualManifest(
      new URL("./visual-baseline-manifest.json", import.meta.url),
    );
    expect(manifest.gaps).toContainEqual({
      id: "people.accepted_row.long_text_overflow",
      status: "open",
      sourceCommit: "d31ece3",
      owner: "Plan 007 People regression/polish",
      evidence: {
        kind: "overflow",
        selector: ".contact-about",
        viewport: { width: 1280, height: 800 },
        clientWidth: 902,
        scrollWidth: 936,
      },
    });
    expect(manifest.gaps).toContainEqual({
      id: "settings.appearance.browser_zoom_200",
      status: "open",
      sourceCommit: "21081f7",
      owner: "Phase 07.8 runtime/accessibility evidence",
      evidence: {
        kind: "unavailable-control",
        mechanism: "Playwright/WebView2 visual lane",
        limitation:
          "No real user/browser/WebView2 zoom control is available; CSS root zoom does not prove media-query or reflow behavior.",
      },
    });
    const invalid = structuredClone(validManifest);
    invalid.gaps = [
      {
        ...manifest.gaps[0],
        baselinePath: "baselines/people-accepted-row-long-text.png",
      },
    ];
    expect(() => validateVisualManifest(invalid)).toThrowError(
      expect.objectContaining({
        issues: expect.arrayContaining([
          "gaps[0].baselinePath is not supported",
        ]),
      }),
    );
  });

  it("does not let a CSS root scale satisfy browser zoom evidence", () => {
    const invalid = structuredClone(validManifest);
    invalid.scenarios[0].id = "settings-appearance-zoom-200";
    invalid.scenarios[0].baselinePath =
      "baselines/settings-appearance-zoom-200.png";
    invalid.scenarios[0].zoom = 200;
    invalid.scenarios[0].visualScale = "css-root-200";
    expect(() => validateVisualManifest(invalid)).toThrowError(
      expect.objectContaining({
        issues: expect.arrayContaining([
          "scenarios[0].zoom must equal 100 because this lane cannot control browser zoom",
          "scenarios[0] css-root-200 must be explicit in its id and baselinePath",
        ]),
      }),
    );
  });
});
