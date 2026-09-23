import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { copyFile, mkdir, readFile } from "node:fs/promises";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { installTauriMock, mockState } from "../product-shell-mock.mjs";
import {
  createVisualRunDirectory,
} from "./artifact-run.mjs";
import {
  bundledChromiumMetadata,
  comparePngFiles,
  launchBundledChromium,
} from "./compare.mjs";
import {
  expectedVisualFingerprint,
  finalizeCiArtifactEvidence,
  writeCiArtifactFailureReport,
} from "./ci-artifact.mjs";
import {
  assertDeclaredVisualRoute,
  readVisualManifest,
  resolveDeclaredBaselinePath,
  resolveRegisteredVisualFixture,
} from "./manifest.mjs";
import { registerSpaceVisualFixtures } from "./space-fixtures.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..", "..");
const manifestPath = path.join(here, "visual-baseline-manifest.json");
const stabilizeCss = await readFile(path.join(here, "stabilize.css"), "utf8");
const vite = path.join(desktopDir, "node_modules", "vite", "bin", "vite.js");
const port = 1437;
const origin = `http://127.0.0.1:${port}`;
const fixtureTimestamp = 1_784_900_900_000;
const runMode = parseMode(process.argv.slice(2));
const outputRoot = await createVisualRunDirectory(
  runMode.ciArtifact ? "ci" : runMode.capture ? "capture" : "local",
);
const actualDir = path.join(outputRoot, "actual");
const comparisonDir = path.join(outputRoot, "comparisons");
const manifest = await readVisualManifest(manifestPath);
const browserMetadata = bundledChromiumMetadata();
const expectedFingerprint = expectedVisualFingerprint(manifest.environment);
const visualFixtures = {
  "uninitialized-account-entry": {
    routeOwner: "document",
    createState() {
      const state = mockState();
      state.snapshot.account = { state: "uninitialized", pairing: null };
      return state;
    },
    arrange: arrangeOnboardingWelcome,
  },
  "ready-account-with-pending-relationship": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangeHomeReadyAttention,
  },
  "ready-account-populated-contacts": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangePeoplePopulated,
  },
  "accepted-contact-local-conversation-page": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangeMessagesClassic,
  },
  "one-local-canvas-with-accepted-contact-panel": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangeMessagesCanvas,
  },
  "ready-account-settings-general": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangeSettingsRoot,
  },
  "ready-account-settings-appearance": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangeSettingsAppearance,
  },
  "ready-account-empty-activity-page": {
    routeOwner: "product-router",
    createState: createEmptyActivityState,
    arrange: arrangeActivityEmpty,
  },
  "ready-account-populated-activity-page": {
    routeOwner: "product-router",
    createState: createPopulatedActivityState,
    arrange: arrangeActivityPopulated,
  },
  "ready-account-open-activity-detail": {
    routeOwner: "product-router",
    createState: createPopulatedActivityState,
    arrange: arrangeActivityDetail,
  },
  "accepted-contact-empty-local-conversation": {
    routeOwner: "product-router",
    createState: createEmptyConversationState,
    arrange: arrangeMessagesClassicEmpty,
  },
  "ready-account-without-attention": {
    routeOwner: "product-router",
    createState: createNoAttentionState,
    arrange: arrangeHomeWithoutAttention,
  },
  "ready-account-accepted-row-focused": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangePeopleAcceptedRowFocused,
  },
  "four-contact-local-canvas": {
    routeOwner: "product-router",
    createState: () => createCanvasState(4),
    arrange: (page) => arrangeMessagesCanvasPanels(page, 4),
  },
  "sixteen-contact-local-canvas": {
    routeOwner: "product-router",
    createState: () => createCanvasState(16),
    arrange: (page) => arrangeMessagesCanvasPanels(page, 16),
  },
  "ready-account-friend-request-modal": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangeFriendRequestModal,
  },
  "ready-account-network-activity-inspector": {
    routeOwner: "product-router",
    createState: createPopulatedActivityState,
    arrange: arrangeNetworkActivityInspector,
  },
  "ready-account-profile-refresh-feedback": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangeProfileRefreshFeedback,
  },
  "ready-account-compact-home": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangeCompactHome,
  },
  "accepted-contact-compact-classic": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangeCompactMessagesClassic,
  },
  "ready-account-compact-friend-request-modal": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangeCompactFriendRequestModal,
  },
  "ready-account-compact-network-activity-sheet": {
    routeOwner: "product-router",
    createState: createPopulatedActivityState,
    arrange: arrangeCompactNetworkActivitySheet,
  },
  "ready-account-light-compact-density": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangeHomeReadyAttention,
  },
  "uninitialized-account-reduced-motion": {
    routeOwner: "document",
    createState() {
      const state = mockState();
      state.snapshot.account = { state: "uninitialized", pairing: null };
      return state;
    },
    arrange: arrangeOnboardingWelcome,
  },
  "ready-account-reduced-transparency-inspector": {
    routeOwner: "product-router",
    createState: createPopulatedActivityState,
    arrange: arrangeReducedTransparencyNetworkActivityInspector,
  },
  "ready-account-forced-colors-settings-general": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangeSettingsRoot,
  },
  "ready-account-css-root-scaled-settings-appearance": {
    routeOwner: "product-router",
    createState: mockState,
    arrange: arrangeCssRootScaledSettingsAppearance,
  },
};
registerSpaceVisualFixtures(visualFixtures);

assert.equal(manifest.mode, "baseline", "visual manifest is not capture-ready");
if (!runMode.ciArtifact) {
  assertEnvironment(manifest.environment, browserMetadata);
}
await mkdir(actualDir, { recursive: true });

let server = null;
let browser = null;
const summaries = [];
let actualFingerprint = createActualVisualFingerprint(browserMetadata, null);
let ciReportWritten = false;
let runFailure = null;

try {
  if (runMode.ciArtifact) {
    await runVisualComparisonSelfTest();
  }
  await assertPortAvailable(port);
  server = spawn(
    process.execPath,
    [vite, "--host", "127.0.0.1", "--port", String(port), "--strictPort"],
    { cwd: desktopDir, stdio: "ignore", windowsHide: true },
  );
  await pollUntil("visual Vite server", 30_000, async () => {
    if (server.exitCode !== null) {
      throw new Error(`visual Vite exited with code ${server.exitCode}`);
    }
    try {
      return (await fetch(origin)).ok;
    } catch {
      return false;
    }
  });
  ({ browser } = await launchBundledChromium());

  for (const scenario of manifest.scenarios) {
    const actualPath = path.join(actualDir, `${scenario.id}.png`);
    const baselinePath = resolveDeclaredBaselinePath(
      here,
      scenario.baselinePath,
    );
    const summary = await renderScenario({
      browser,
      scenario,
      actualPath,
    });
    if (runMode.capture) {
      await mkdir(path.dirname(baselinePath), { recursive: true });
      await copyFile(actualPath, baselinePath);
    } else if (!runMode.ciArtifact) {
      const result = await comparePngFiles({
        browser,
        expectedPath: baselinePath,
        actualPath,
        reportDir: comparisonDir,
        reportName: scenario.id,
        thresholds: manifest.comparison,
      });
      if (!result.pass) {
        throw new Error(
          `${scenario.id} differs by ${result.differingPixels} pixels; report: ${path.join(comparisonDir, scenario.id)}`,
        );
      }
    }
    summaries.push(summary);
  }
  if (runMode.ciArtifact) {
    actualFingerprint = createActualVisualFingerprint(
      browserMetadata,
      summaries[0]?.runtimeFingerprint ?? null,
    );
    try {
      const report = await finalizeCiArtifactEvidence({
        currentRoot: outputRoot,
        manifest,
        expectedFingerprint,
        actualFingerprint,
        scenarios: summaries.map(ciScenarioEvidence),
        compareScenario: async (scenario) => {
          const declared = manifest.scenarios.find(
            (candidate) => candidate.id === scenario.id,
          );
          assert.ok(declared, `CI visual scenario is undeclared: ${scenario.id}`);
          return comparePngFiles({
            browser,
            expectedPath: resolveDeclaredBaselinePath(
              here,
              declared.baselinePath,
            ),
            actualPath: path.join(outputRoot, scenario.currentPng),
            reportDir: comparisonDir,
            reportName: scenario.id,
            thresholds: manifest.comparison,
          });
        },
      });
      ciReportWritten = true;
      process.stdout.write(
        `CI visual comparison=${report.comparison}; mismatches=${report.fingerprint.mismatches.length}\n`,
      );
    } catch (error) {
      ciReportWritten = true;
      throw error;
    }
  }
} catch (error) {
  runFailure = error;
  if (runMode.ciArtifact && !ciReportWritten) {
    actualFingerprint = createActualVisualFingerprint(
      browserMetadata,
      summaries[0]?.runtimeFingerprint ?? null,
    );
    await writeCiArtifactFailureReport({
      currentRoot: outputRoot,
      manifest,
      expectedFingerprint,
      actualFingerprint,
      scenarios: summaries.map(ciScenarioEvidence),
      failure: error,
    });
    ciReportWritten = true;
  }
} finally {
  await browser?.close().catch(() => undefined);
  if (server !== null) await stopServer(server);
}

if (runFailure !== null) throw runFailure;

process.stdout.write(
  [
    `Visual ${runMode.capture ? "capture" : runMode.ciArtifact ? "CI artifact" : "comparison"} passed.`,
    ...summaries.map(
      ({ id, width, height, title }) =>
        `${id}: ${width}x${height} - ${title}`,
    ),
    runMode.capture
      ? `baselines: ${path.join(here, "baselines")}`
      : `report: ${outputRoot}`,
    "",
  ].join("\n"),
);

async function renderScenario({ browser, scenario, actualPath }) {
  const fixture = resolveRegisteredVisualFixture(
    visualFixtures,
    scenario.fixture,
  );
  const state = fixture.createState();
  const accountId =
    state.snapshot.account.state === "ready"
      ? state.snapshot.account.accountId
      : null;
  assert.equal(
    Boolean(fixture.longText),
    scenario.longText,
    `${scenario.id} longText contract does not match its registered fixture`,
  );
  const context = await browser.newContext({
    locale: "en-US",
    viewport: scenario.viewport,
    deviceScaleFactor: manifest.environment.deviceScaleFactor,
    locale: manifest.environment.locale,
    timezoneId: manifest.environment.timezoneId,
    colorScheme: scenario.colorScheme,
    reducedMotion: scenario.reducedMotion ? "reduce" : "no-preference",
    forcedColors: scenario.forcedColors ? "active" : "none",
  });
  if (accountId !== null) {
    await context.addInitScript(installVisualPreferences, {
      accountId,
      density: scenario.density,
      reducedTransparency: scenario.reducedTransparency,
    });
  }
  await context.addInitScript(installTauriMock, state);
  if (fixture.install !== undefined) {
    await context.addInitScript(fixture.install);
  }
  await context.addInitScript(freezeRuntime, {
    timestamp: fixtureTimestamp,
    uuidSeed: scenario.id,
  });
  const externalRequests = [];
  await context.route("**/*", async (route) => {
    const requestUrl = route.request().url();
    if (isAllowedRequest(requestUrl)) {
      await route.continue();
    } else {
      externalRequests.push(requestUrl);
      await route.abort("blockedbyclient");
    }
  });
  const page = await context.newPage();
  const pageErrors = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  try {
    await page.goto(origin, { waitUntil: "domcontentloaded" });
    await applyVisualScenarioContract(page, scenario);
    await fixture.arrange(page);
    await assertVisualScenarioContract(page, scenario, accountId);
    await page.addStyleTag({ content: stabilizeCss });
    const runtimeFingerprint = await stabilizePage(page, {
      strictFonts: !runMode.ciArtifact,
    });
    assertDeclaredVisualRoute(
      scenario.route,
      await renderedRoute(page, fixture.routeOwner),
    );
    const measurements = await inspectPage(page, scenario);
    assert.deepEqual(pageErrors, [], `${scenario.id} emitted page errors`);
    assert.deepEqual(
      externalRequests,
      [],
      `${scenario.id} attempted external requests`,
    );
    await page.screenshot({
      path: actualPath,
      animations: "disabled",
      fullPage: false,
    });
    return { ...measurements, runtimeFingerprint };
  } finally {
    await context.close();
  }
}

async function arrangeOnboardingWelcome(page) {
  await page
    .getByRole("heading", { name: "Your Hub account", exact: true })
    .waitFor();
}

async function arrangeHomeReadyAttention(page) {
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page
    .locator(".home-attention")
    .getByText(/pending relationship record/iu)
    .waitFor();
}

async function arrangePeoplePopulated(page) {
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  await page
    .locator('.friends-main [data-contact-state="accepted"] .contact-row')
    .getByText("Ada", { exact: true })
    .waitFor();
}

async function arrangeMessagesClassic(page) {
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.getByRole("link", { name: "Messages", exact: true }).click();
  await page
    .getByRole("link", { name: "Open conversation with Ada", exact: true })
    .click();
  await page
    .locator(".messages-workspace")
    .getByText("Private message 12 from encrypted local history", {
      exact: true,
    })
    .waitFor();
}

async function arrangeMessagesCanvas(page) {
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.getByRole("link", { name: "Messages", exact: true }).click();
  await page
    .getByRole("heading", { name: "Choose an accepted person", exact: true })
    .waitFor();
  await page.getByRole("button", { name: "Create Canvas", exact: true }).click();
  await page.getByPlaceholder("Name this Canvas").fill("Planning");
  await page.getByRole("button", { name: "Create", exact: true }).click();
  await page.getByRole("heading", { name: "Planning", exact: true }).waitFor();
  await page.getByRole("button", { name: "Add panel", exact: true }).click();
  await page.locator(".canvas-empty-picker select").selectOption({ label: "Ada" });
  await page.getByRole("button", { name: "Add panel", exact: true }).click();
  await page.getByRole("button", { name: "Focus Ada panel" }).waitFor();
  await page
    .locator(".messages-workspace")
    .getByText("Private message 12 from encrypted local history", {
      exact: true,
    })
    .waitFor();
}

async function arrangeSettingsRoot(page) {
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.getByRole("link", { name: "Settings", exact: true }).click();
  await page.getByRole("heading", { name: "Settings", exact: true }).waitFor();
  const pane = page.locator(".settings-route .settings-pane");
  await pane
    .getByRole("heading", { name: "General", exact: true })
    .waitFor();
  await pane
    .getByText(
      "English is the only bundled language. No language selector is shown until another catalog ships.",
      { exact: true },
    )
    .waitFor();
}

async function arrangeSettingsAppearance(page) {
  await arrangeSettingsRoot(page);
  await page
    .locator(".settings-navigator-wide")
    .getByRole("link", { name: "Appearance & motion", exact: true })
    .click();
  await page
    .locator(".settings-pane")
    .getByRole("heading", { name: "Appearance & motion", exact: true })
    .waitFor();
  await page.getByLabel("Appearance preview", { exact: true }).waitFor();
}

async function arrangeCssRootScaledSettingsAppearance(page) {
  await arrangeSettingsAppearance(page);
  const pane = page.locator(".settings-pane");
  const controls = pane.locator("select, button");
  const controlCount = await controls.count();
  assert.ok(
    controlCount >= 9,
    "CSS-root-scaled Appearance fixture did not render its preference controls",
  );
  for (let index = 0; index < controlCount; index += 1) {
    const control = controls.nth(index);
    await control.scrollIntoViewIfNeeded();
    await assertScrollableControlWithinViewport(
      control,
      `CSS-root-scaled Appearance control ${index + 1}`,
    );
  }
  await pane.evaluate((element) => {
    element.scrollTop = 0;
    element.scrollLeft = 0;
  });
  const outerScroll = await page.evaluate(() => {
    const productView = document.querySelector(".product-view");
    if (productView instanceof HTMLElement) {
      productView.scrollTop = 0;
      productView.scrollLeft = 0;
    }
    window.scrollTo(0, 0);
    if (document.scrollingElement !== null) {
      document.scrollingElement.scrollTop = 0;
      document.scrollingElement.scrollLeft = 0;
    }
    return productView instanceof HTMLElement
      ? { top: productView.scrollTop, left: productView.scrollLeft }
      : null;
  });
  assert.deepEqual(
    outerScroll,
    { top: 0, left: 0 },
    "CSS-root-scaled Appearance did not return the product viewport to its origin",
  );
  assert.deepEqual(
    await pane.evaluate((element) => ({
      top: element.scrollTop,
      left: element.scrollLeft,
    })),
    { top: 0, left: 0 },
    "CSS-root-scaled Appearance did not return to its stable origin",
  );
}

async function arrangeActivityEmpty(page) {
  await openActivityRoute(page);
  await page
    .locator(".activity-route")
    .getByText("No activity yet.", { exact: true })
    .waitFor();
  assert.equal(
    await page.locator(".activity-route .activity-item").count(),
    0,
    "empty activity fixture rendered delivery rows",
  );
}

async function arrangeActivityPopulated(page) {
  await openActivityRoute(page);
  await page.locator(".activity-route .activity-item").first().waitFor();
  await page
    .locator(".activity-route .activity-item")
    .first()
    .getByText("Received", { exact: true })
    .waitFor();
}

async function arrangeActivityDetail(page) {
  await arrangeActivityPopulated(page);
  const summary = page
    .locator(".activity-route .activity-item summary")
    .first();
  await summary.click();
  await page
    .locator(".activity-route .activity-item")
    .first()
    .getByText("Packet ID", { exact: true })
    .waitFor();
  assert.equal(
    await summary.evaluate((element) => element.parentElement?.open),
    true,
    "activity detail disclosure did not open",
  );
}

async function arrangeMessagesClassicEmpty(page) {
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.getByRole("link", { name: "Messages", exact: true }).click();
  await page
    .getByRole("link", { name: "Open conversation with Ada", exact: true })
    .click();
  await page
    .locator(".messages-workspace")
    .getByText("No messages in this device's history.", { exact: true })
    .waitFor();
}

async function arrangeHomeWithoutAttention(page) {
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  assert.equal(
    await page.locator(".home-attention").count(),
    0,
    "Home without attention retained filler geometry",
  );
}

async function arrangePeopleAcceptedRowFocused(page) {
  await arrangePeoplePopulated(page);
  const row = page.locator(
    `.friends-main [data-contact-state="accepted"] [data-contact-account-id="${"b".repeat(64)}"]`,
  );
  const action = row.getByRole("button", {
    name: "Message Ada",
    exact: true,
  });
  await action.focus();
  await row.locator(".connection-row-highlight").waitFor();
  assert.equal(
    await action.evaluate((element) => element === document.activeElement),
    true,
    "accepted contact action did not retain keyboard focus",
  );
}

async function arrangeMessagesCanvasPanels(page, panelCount) {
  const names = canvasContactNames(panelCount);
  await page.setViewportSize({ width: 2560, height: 2400 });
  await createCanvasWithFirstPanel(page, names[0]);
  if (panelCount === 4) {
    await addCanvasPanel(page, names[1], "right");
    await focusCanvasPanel(page, names[0]);
    await addCanvasPanel(page, names[2], "below");
    await focusCanvasPanel(page, names[1]);
    await addCanvasPanel(page, names[3], "below");
  } else if (panelCount === 16) {
    for (const name of names.slice(1, 4)) {
      await addCanvasPanel(page, name, "right");
    }
    let nextName = 4;
    for (const columnName of names.slice(0, 4)) {
      await focusCanvasPanel(page, columnName);
      for (let row = 1; row < 4; row += 1) {
        await addCanvasPanel(page, names[nextName], "below");
        nextName += 1;
      }
    }
  } else {
    throw new Error(`Unsupported visual Canvas panel count: ${panelCount}`);
  }
  await page.waitForFunction(
    (expected) =>
      document.querySelectorAll("[data-canvas-panel-container-id]").length ===
      expected,
    panelCount,
  );
  assert.equal(
    await currentCanvasPanelCount(page),
    panelCount,
    `Canvas did not commit exactly ${panelCount} panels`,
  );
  await page.setViewportSize({ width: 1280, height: 800 });
}

async function createCanvasWithFirstPanel(page, name) {
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.getByRole("link", { name: "Messages", exact: true }).click();
  await page
    .getByRole("heading", { name: "Choose an accepted person", exact: true })
    .waitFor();
  await page.getByRole("button", { name: "Create Canvas", exact: true }).click();
  await page.getByPlaceholder("Name this Canvas").fill("Workspace");
  await page.getByRole("button", { name: "Create", exact: true }).click();
  await page.getByRole("heading", { name: "Workspace", exact: true }).waitFor();
  await page.getByRole("button", { name: "Add panel", exact: true }).click();
  await page.locator(".canvas-empty-picker select").selectOption({ label: name });
  await page.getByRole("button", { name: "Add panel", exact: true }).click();
  await focusCanvasPanel(page, name);
}

async function addCanvasPanel(page, name, edge) {
  await page.getByLabel("Manage Canvas panels", { exact: true }).click();
  const tools = page.locator(".canvas-panel-tools-popover");
  await tools.getByRole("combobox").selectOption({ label: name });
  await tools
    .getByRole("button", {
      name: `Split ${edge}`,
      exact: true,
    })
    .click();
  await focusCanvasPanel(page, name);
}

async function focusCanvasPanel(page, name) {
  const control = page.getByRole("button", {
    name: `Focus ${name} panel`,
    exact: true,
  });
  await control.waitFor();
  await control.click();
}

async function currentCanvasPanelCount(page) {
  return page.evaluate(async () => {
    const { uiLayoutStore } = await import(
      "/src/state/layout/uiLayoutStore.ts"
    );
    const document = uiLayoutStore.getState().document;
    const destination = document.messages.lastDestination;
    return destination.type !== "canvas"
      ? 0
      : Object.keys(
          document.messages.canvases[destination.canvasId]?.panels ?? {},
        ).length;
  });
}

async function arrangeFriendRequestModal(page) {
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  await page.getByRole("button", { name: "Add person", exact: true }).click();
  await assertOpenUtilityOwner(page, "modal", "friend-request", {
    accountId: "a".repeat(64),
  }, "add-person-trigger");
  const dialog = page.getByRole("dialog", {
    name: "Add person",
    exact: true,
  });
  await dialog.waitFor();
  await dialog.getByRole("button", { name: "Send request" }).waitFor();
}

async function arrangeNetworkActivityInspector(page) {
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page
    .locator('.product-topbar [data-focus-origin="activity-trigger"]')
    .click();
  const host = page.locator(
    '.utility-inspector-host[data-utility-kind="network-activity"][data-utility-target="recent"]',
  );
  await host.waitFor({ state: "attached" });
  assert.equal(await host.count(), 1, "network inspector host was duplicated");
  await assertOpenUtilityOwner(page, "inspector", "network-activity", {
    scope: "recent",
  }, "activity-trigger");
  const sidebar = page.locator("#activity-sidebar");
  await sidebar
    .getByRole("heading", { name: "Network activity", exact: true })
    .waitFor();
  await sidebar
    .getByRole("button", { name: "Show all activity", exact: true })
    .waitFor();
}

async function arrangeReducedTransparencyNetworkActivityInspector(page) {
  await arrangeNetworkActivityInspector(page);
  const sidebar = page.locator("#activity-sidebar");
  assert.equal(
    await sidebar.evaluate((element) => getComputedStyle(element).backdropFilter),
    "none",
    "reduced-transparency preference did not remove inspector backdrop filtering",
  );
  assert.equal(
    await page.locator("html").getAttribute("data-hub-reduced-transparency"),
    "true",
    "reduced-transparency preference did not reach the document root",
  );
}


async function arrangeProfileRefreshFeedback(page) {
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.getByRole("button", { name: "Edit profile", exact: true }).click();
  await page.getByRole("dialog", { name: "Edit profile", exact: true }).waitFor();
  await page.evaluate(() =>
    window.__HUB_TEST__.failNext(
      "update_profile",
      "profile_refresh_pending",
    ),
  );
  await page.getByRole("button", { name: "Save", exact: true }).click();
  const owner = `${"a".repeat(64)}:profile:${"a".repeat(64)}:2`;
  const ribbon = page.locator(
    `.feedback-ribbon[data-feedback-owner="${owner}"][data-feedback-placement="entity"]`,
  );
  await ribbon.waitFor({ state: "attached" });
  await assertOpenFeedbackOwner(page, owner, {
    placement: "entity",
    message: "profile-refresh-pending",
  });
  await ribbon
    .getByText("Profile saved. The local view has not refreshed yet.", {
      exact: true,
    })
    .waitFor();
  assert.equal(
    await page.getByRole("dialog", { name: "Edit profile" }).count(),
    0,
    "feedback fixture retained the owning modal",
  );
}

async function assertOpenFeedbackOwner(page, ownerKey, expected) {
  const notice = await page.evaluate(
    async ({ key }) => {
      const { feedbackStore } = await import(
        "/src/state/utility/feedbackStore.ts"
      );
      const { feedbackOwnerKey } = await import(
        "/src/features/feedback/feedbackModel.ts"
      );
      return (
        Object.values(feedbackStore.getState().notices).find(
          (candidate) => feedbackOwnerKey(candidate.owner) === key,
        ) ?? null
      );
    },
    { key: ownerKey },
  );
  assert.ok(notice, "feedback did not expose its semantic owner");
  assert.equal(notice.placement, expected.placement);
  assert.equal(notice.message, expected.message);
}

async function assertOpenUtilityOwner(page, slot, kind, target, origin) {
  const descriptor = await page.evaluate(
    async ({ slotName }) => {
      const { utilityStore } = await import(
        "/src/state/utility/utilityStore.ts"
      );
      const owner = utilityStore.getState()[slotName];
      return owner.status === "open" ? owner.descriptor : null;
    },
    { slotName: slot },
  );
  assert.deepEqual(
    descriptor,
    { kind, target, origin },
    `${slot} did not expose the expected semantic owner`,
  );
}

async function arrangeCompactHome(page) {
  await arrangeHomeReadyAttention(page);
  await assertCompactShell(page, 640, 800);
}

async function arrangeCompactMessagesClassic(page) {
  await arrangeMessagesClassic(page);
  await assertCompactShell(page, 640, 800);
  assert.equal(
    await page.locator(".messages-view-rail").evaluate(
      (element) => getComputedStyle(element).display,
    ),
    "flex",
    "640px Messages did not preserve noncompact rail ownership",
  );
  assert.equal(
    await page
      .getByRole("button", {
        name: "Customize Classic appearance",
        exact: true,
      })
      .count(),
    1,
    "640px Classic route lost appearance access",
  );
  assert.equal(
    await page.locator(".canvas-functional").count(),
    0,
    "compact Classic route rendered a Canvas workspace",
  );
  const viewBounds = await page.locator(".product-view").boundingBox();
  const conversationBounds = await page
    .locator(".messages-conversation")
    .boundingBox();
  assert.ok(
    viewBounds !== null &&
      conversationBounds !== null &&
      Math.abs(conversationBounds.x - viewBounds.x) <= 1 &&
      Math.abs(
        conversationBounds.x +
          conversationBounds.width -
          (viewBounds.x + viewBounds.width),
      ) <= 1,
    "compact conversation retained unreachable horizontal padding",
  );
  await assertVisibleControlsWithinViewport(
    page.locator(".message-composer"),
    "compact Messages composer",
  );
}

async function arrangeCompactFriendRequestModal(page) {
  await arrangeFriendRequestModal(page);
  const dialog = page.getByRole("dialog", {
    name: "Add person",
    exact: true,
  });
  assert.equal(
    await dialog.getAttribute("aria-modal"),
    "true",
    "compact blocking surface stopped being a modal",
  );
  for (const selector of [".product-topbar", ".hub-dock", ".product-view"]) {
    assert.equal(
      await page.locator(selector).getAttribute("inert"),
      "",
      `${selector} was not inert behind the compact modal`,
    );
  }
  await assertElementWithinViewport(dialog, "compact Add person modal", {
    minimumWidthShare: 0.7,
    minimumHeightShare: 0,
  });
  await assertVisibleControlsWithinViewport(
    dialog,
    "compact Add person modal",
  );
}

async function arrangeCompactNetworkActivitySheet(page) {
  await page.setViewportSize({ width: 1280, height: 800 });
  await arrangeNetworkActivityInspector(page);
  const host = page.locator(
    '.utility-inspector-host[data-utility-kind="network-activity"][data-utility-target="recent"]',
  );
  const wideSession = await host.getAttribute("data-utility-session");
  assert.ok(wideSession !== null, "wide inspector session was not rendered");
  await page.setViewportSize({ width: 390, height: 844 });
  const sidebar = page.locator("#activity-sidebar");
  await sidebar
    .getByRole("heading", { name: "Network activity", exact: true })
    .waitFor();
  assert.equal(
    await host.getAttribute("data-utility-session"),
    wideSession,
    "responsive sheet adaptation changed utility session",
  );
  assert.equal(
    await host.count(),
    1,
    "responsive sheet adaptation duplicated its rendered owner",
  );
  await assertOpenUtilityOwner(page, "inspector", "network-activity", {
    scope: "recent",
  }, "activity-trigger");
  assert.equal(
    await sidebar.evaluate((element) => getComputedStyle(element).position),
    "fixed",
    "compact Network Activity did not render as a sheet",
  );
  await assertElementWithinViewport(
    sidebar,
    "compact Network Activity sheet",
    {
      minimumWidthShare: 0.9,
      minimumHeightShare: 0.9,
    },
  );
  await assertVisibleControlsWithinViewport(
    sidebar.locator(".activity-sidebar-header"),
    "compact Network Activity sheet header",
  );
}

async function assertCompactShell(page, width, height) {
  const geometry = await page.evaluate(() => {
    const shell = document.querySelector(".product-shell");
    const dock = document.querySelector(".hub-dock");
    const topbar = document.querySelector(".product-topbar");
    const view = document.querySelector(".product-view");
    if (
      !(shell instanceof HTMLElement) ||
      !(dock instanceof HTMLElement) ||
      !(topbar instanceof HTMLElement) ||
      !(view instanceof HTMLElement)
    ) {
      return null;
    }
    const bounds = (element) => {
      const rect = element.getBoundingClientRect();
      return {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
        width: rect.width,
        height: rect.height,
      };
    };
    return {
      shell: bounds(shell),
      dock: bounds(dock),
      topbar: bounds(topbar),
      view: bounds(view),
      dockDirection: getComputedStyle(dock).flexDirection,
    };
  });
  assert.ok(geometry, "compact shell geometry was not rendered");
  assert.equal(geometry.dockDirection, "column");
  assert.ok(
    geometry.shell.width <= width + 1 &&
      geometry.shell.height <= height + 1 &&
      geometry.dock.width <= 49 &&
      geometry.view.left >= geometry.dock.right - 1 &&
      geometry.view.right <= width + 1 &&
      geometry.view.bottom <= height + 1 &&
      geometry.topbar.right <= width + 1,
    `compact shell escaped ${width}x${height}: ${JSON.stringify(geometry)}`,
  );
  await assertVisibleControlsWithinViewport(
    page.locator(".product-topbar"),
    "compact topbar",
  );
}

async function assertElementWithinViewport(locator, label, {
  minimumWidthShare,
  minimumHeightShare,
}) {
  const bounds = await locator.boundingBox();
  const viewport = await locator.evaluate(() => ({
    width: window.innerWidth,
    height: window.innerHeight,
  }));
  assert.ok(bounds !== null && viewport !== null, `${label} bounds are missing`);
  assert.ok(
    bounds.x >= -1 &&
      bounds.y >= -1 &&
      bounds.x + bounds.width <= viewport.width + 1 &&
      bounds.y + bounds.height <= viewport.height + 1 &&
      bounds.width >= viewport.width * minimumWidthShare &&
      bounds.height >= viewport.height * minimumHeightShare,
    `${label} escaped the viewport: ${JSON.stringify({ bounds, viewport })}`,
  );
}

async function assertVisibleControlsWithinViewport(root, label) {
  const failures = await root
    .locator("button, input, textarea, select, summary, a[href]")
    .evaluateAll((controls) =>
      controls.flatMap((control) => {
        const style = getComputedStyle(control);
        const rect = control.getBoundingClientRect();
        if (
          style.display === "none" ||
          style.visibility === "hidden" ||
          rect.width === 0 ||
          rect.height === 0
        ) {
          return [];
        }
        const reachable =
          rect.left >= -1 &&
          rect.top >= -1 &&
          rect.right <= window.innerWidth + 1 &&
          rect.bottom <= window.innerHeight + 1;
        return reachable
          ? []
          : [
              {
                name:
                  control.getAttribute("aria-label") ??
                  control.textContent?.trim() ??
                  control.tagName,
                rect: {
                  left: rect.left,
                  top: rect.top,
                  right: rect.right,
                  bottom: rect.bottom,
                },
              },
            ];
      }),
    );
  assert.deepEqual(failures, [], `${label} has unreachable controls`);
}

async function assertScrollableControlWithinViewport(control, label) {
  const geometry = await control.evaluate((element) => {
    const rect = element.getBoundingClientRect();
    return {
      left: rect.left,
      top: rect.top,
      right: rect.right,
      bottom: rect.bottom,
      viewportWidth: window.innerWidth,
      viewportHeight: window.innerHeight,
    };
  });
  assert.ok(
    geometry.left >= -1 &&
      geometry.top >= -1 &&
      geometry.right <= geometry.viewportWidth + 1 &&
      geometry.bottom <= geometry.viewportHeight + 1,
    `${label} could not be reached by scrolling: ${JSON.stringify(geometry)}`,
  );
}

async function openActivityRoute(page) {
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page
    .locator('.product-topbar [data-focus-origin="activity-trigger"]')
    .click();
  await page
    .getByRole("button", { name: "Show all activity", exact: true })
    .click();
  await page
    .getByRole("heading", { name: "All network activity", exact: true })
    .waitFor();
}

function createEmptyActivityState() {
  const state = mockState();
  state.activity = [];
  state.providerActivity = [];
  state.activityPages = [];
  return state;
}

function createPopulatedActivityState() {
  const state = mockState();
  state.providerActivity = [];
  state.activity = state.activity.map((item) => ({
    ...item,
    createdAtMs: fixtureTimestamp,
    localDelivery:
      item.localDelivery === null
        ? null
        : {
            ...item.localDelivery,
            lastAttemptAtMs: fixtureTimestamp,
            terminalAtMs: fixtureTimestamp,
          },
  }));
  state.activityPages = [];
  return state;
}

function createEmptyConversationState() {
  const state = mockState();
  state.conversationPages = [
    {
      beforeSeq: null,
      response: {
        revision: state.snapshot.revision,
        messages: [],
        nextBeforeSeq: null,
        readThroughSeq: null,
      },
    },
  ];
  return state;
}

function createNoAttentionState() {
  const state = mockState();
  state.snapshot.account.contacts =
    state.snapshot.account.contacts.filter(
      (contact) => contact.state !== "pending",
    );
  return state;
}

function createCanvasState(panelCount) {
  const state = mockState();
  state.conversationPages = [];
  const accepted = state.snapshot.account.contacts.find(
    (contact) => contact.state === "accepted",
  );
  assert.ok(accepted, "visual Canvas fixture requires an accepted contact");
  const names = canvasContactNames(panelCount);
  for (let index = 1; index < names.length; index += 1) {
    state.snapshot.account.contacts.push({
      ...structuredClone(accepted),
      accountId: (index + 12).toString(16).padStart(64, "0"),
      profile: {
        ...structuredClone(accepted.profile),
        displayName: names[index],
        about: `Local contact ${String(index + 1).padStart(2, "0")}`,
        revision: accepted.profile.revision + index,
      },
    });
  }
  return state;
}

function canvasContactNames(panelCount) {
  return Array.from({ length: panelCount }, (_, index) =>
    index === 0 ? "Ada" : `Person ${String(index + 1).padStart(2, "0")}`,
  );
}

async function renderedRoute(page, owner) {
  if (owner === "document") return new URL(page.url()).pathname;
  if (owner === "product-router") {
    return page.evaluate(async () => {
      const { productRouter } = await import("/src/app/router/router.tsx");
      return productRouter.state.location.pathname;
    });
  }
  throw new Error(`Unsupported visual route owner: ${String(owner)}`);
}

async function applyVisualScenarioContract(page, scenario) {
  await page.evaluate(({ visualScale }) => {
    document.documentElement.style.zoom =
      visualScale === "css-root-200" ? "2" : "";
  }, { visualScale: scenario.visualScale });
}

async function assertVisualScenarioContract(page, scenario, accountId) {
  if (accountId !== null) {
    await page.waitForFunction(
      ({ density, reducedTransparency }) =>
        document.documentElement.dataset.hubDensity === density &&
        document.documentElement.dataset.hubReducedTransparency ===
          String(reducedTransparency),
      {
        density: scenario.density,
        reducedTransparency: scenario.reducedTransparency,
      },
    );
  }
  const actual = await page.evaluate(async ({ readyAccountId }) => {
    const root = document.documentElement;
    const computed = getComputedStyle(root);
    let stored = null;
    let committed = null;
    if (readyAccountId !== null) {
      const [{ preferencesStorageKey }, { preferencesStore }] =
        await Promise.all([
          import("/src/state/preferences/storage.ts"),
          import("/src/state/preferences/preferencesStore.ts"),
        ]);
      const serialized = localStorage.getItem(
        preferencesStorageKey(readyAccountId),
      );
      stored = serialized === null ? null : JSON.parse(serialized);
      committed = preferencesStore.getState().committed;
    }
    return {
      colorSchemeLight: matchMedia(
        "(prefers-color-scheme: light)",
      ).matches,
      reducedMotion: matchMedia(
        "(prefers-reduced-motion: reduce)",
      ).matches,
      forcedColors: matchMedia("(forced-colors: active)").matches,
      density: root.dataset.hubDensity ?? null,
      reducedTransparency:
        root.dataset.hubReducedTransparency ?? null,
      routeMotion: computed
        .getPropertyValue("--hub-motion-route")
        .trim(),
      comfortableControlHeight: computed
        .getPropertyValue("--hub-control-default")
        .trim(),
      computedColorScheme: computed.colorScheme,
      cssRootScale: Number.parseFloat(computed.zoom),
      inlineZoom: root.style.zoom,
      stored,
      committed,
    };
  }, { readyAccountId: accountId });
  assert.equal(
    actual.colorSchemeLight,
    scenario.colorScheme === "light",
    `${scenario.id} colorScheme media contract was not applied`,
  );
  assert.ok(
    actual.computedColorScheme.includes(scenario.colorScheme),
    `${scenario.id} colorScheme did not reach computed document state`,
  );
  assert.equal(
    actual.reducedMotion,
    scenario.reducedMotion,
    `${scenario.id} reducedMotion media contract was not applied`,
  );
  assert.equal(
    actual.routeMotion === "0ms",
    scenario.reducedMotion,
    `${scenario.id} reducedMotion did not reach motion tokens`,
  );
  assert.equal(
    actual.forcedColors,
    scenario.forcedColors,
    `${scenario.id} forcedColors media contract was not applied`,
  );
  assert.equal(
    scenario.zoom,
    100,
    `${scenario.id} claimed browser zoom that this lane cannot apply`,
  );
  assert.equal(
    actual.cssRootScale,
    scenario.visualScale === "css-root-200" ? 2 : 1,
    `${scenario.id} visualScale did not reach computed CSS root state`,
  );
  assert.equal(
    actual.inlineZoom,
    scenario.visualScale === "css-root-200" ? "2" : "",
    `${scenario.id} visualScale did not reach the document root`,
  );
  if (accountId === null) {
    assert.equal(
      scenario.density,
      "comfortable",
      `${scenario.id} cannot apply a non-default density without a ready account`,
    );
    assert.equal(
      scenario.reducedTransparency,
      false,
      `${scenario.id} cannot apply reduced transparency without a ready account`,
    );
    assert.equal(
      actual.density,
      null,
      `${scenario.id} fabricated a persisted density before account setup`,
    );
    assert.equal(
      actual.reducedTransparency,
      null,
      `${scenario.id} fabricated a material preference before account setup`,
    );
    assert.equal(
      actual.comfortableControlHeight,
      "44px",
      `${scenario.id} did not retain the comfortable density fallback`,
    );
    return;
  }
  assert.equal(actual.density, scenario.density);
  assert.equal(
    actual.reducedTransparency,
    String(scenario.reducedTransparency),
  );
  assert.equal(actual.stored?.accountId, accountId);
  assert.equal(actual.stored?.density, scenario.density);
  assert.equal(
    actual.stored?.material,
    scenario.reducedTransparency
      ? "reduced-transparency"
      : "soft-glass",
  );
  assert.equal(actual.committed?.accountId, accountId);
  assert.equal(actual.committed?.density, scenario.density);
  assert.equal(
    actual.committed?.material,
    scenario.reducedTransparency
      ? "reduced-transparency"
      : "soft-glass",
  );
}

async function stabilizePage(page, { strictFonts }) {
  await page.evaluate(async () => {
    for (const video of document.querySelectorAll("video")) {
      video.pause();
      if (video.readyState >= HTMLMediaElement.HAVE_METADATA) {
        try {
          video.currentTime = 0;
        } catch {
          // Poster remains the deterministic fallback.
        }
      }
    }
    await document.fonts.ready;
    await Promise.all(
      [...document.images]
        .filter((image) => !image.complete)
        .map((image) => image.decode()),
    );
  });
  await page.waitForFunction(
    () => [...document.images].every((image) => image.complete),
  );
  const runtime = await page.evaluate((fonts) => {
    const resolved = Intl.DateTimeFormat().resolvedOptions();
    return {
      deviceScaleFactor: window.devicePixelRatio,
      locale: resolved.locale,
      timezoneId: resolved.timeZone,
      fonts: fonts.map((name) => ({
        name,
        ready: document.fonts.check(`16px "${name}"`),
      })),
    };
  }, manifest.environment.fonts);
  if (strictFonts) {
    assert.equal(
      runtime.fonts.every((font) => font.ready),
      true,
      `visual fonts are not ready: ${JSON.stringify(runtime.fonts)}`,
    );
  }
  return runtime;
}

async function inspectPage(page, scenario) {
  const result = await page.evaluate(() => ({
    title: document.querySelector("h1")?.textContent?.trim() ?? document.title,
    documentWidth: document.documentElement.scrollWidth,
    viewportWidth: window.innerWidth,
    text: document.body.innerText,
    visiblePixels:
      document.body.getBoundingClientRect().width *
      document.body.getBoundingClientRect().height,
  }));
  const inspectedText =
    scenario.id === "utility-profile-refresh-feedback"
      ? result.text.replace(
          "Diagnostic code: profile_refresh_pending",
          "",
        )
      : result.text;
  assert.ok(result.visiblePixels > 0, `${scenario.id} rendered a blank page`);
  assert.ok(
    result.documentWidth <= result.viewportWidth + 1,
    `${scenario.id} overflowed horizontally: ${result.documentWidth}/${result.viewportWidth}`,
  );
  assert.equal(
    /Hub could not be opened|Diagnostic code:/u.test(inspectedText),
    false,
    `${scenario.id} rendered an error surface`,
  );
  assert.equal(
    /seed words|private key/iu.test(result.text),
    false,
    `${scenario.id} exposed secret-bearing copy`,
  );
  return {
    id: scenario.id,
    width: scenario.viewport.width,
    height: scenario.viewport.height,
    title: result.title,
  };
}

function isAllowedRequest(requestUrl) {
  if (requestUrl.startsWith("data:") || requestUrl.startsWith("blob:")) {
    return true;
  }
  try {
    return new URL(requestUrl).origin === origin;
  } catch {
    return false;
  }
}

function freezeRuntime({ timestamp, uuidSeed }) {
  const NativeDate = Date;
  class FrozenDate extends NativeDate {
    constructor(...args) {
      super(...(args.length === 0 ? [timestamp] : args));
    }
    static now() {
      return timestamp;
    }
  }
  Object.defineProperty(window, "Date", { value: FrozenDate });
  let counter = 0;
  Object.defineProperty(crypto, "randomUUID", {
    configurable: true,
    value: () => {
      counter += 1;
      const tail = String(counter).padStart(12, "0");
      return `00000000-0000-4000-8000-${tail}`;
    },
  });
  Reflect.set(window, "__HUB_VISUAL_FIXTURE__", uuidSeed);
}

function installVisualPreferences({
  accountId,
  density,
  reducedTransparency,
}) {
  const preferences = {
    version: 1,
    accountId,
    theme: "system",
    material: reducedTransparency
      ? "reduced-transparency"
      : "soft-glass",
    motion: "system",
    ambientEffects: "low",
    density,
    backgroundPreset: null,
  };
  localStorage.setItem(
    `hub.preferences.v1.${encodeURIComponent(accountId)}`,
    JSON.stringify(preferences),
  );
}

function assertEnvironment(environment, metadata) {
  const actual = {
    platform: process.platform,
    architecture: process.arch,
    nodeVersion: process.versions.node,
    playwrightCoreVersion: metadata.playwrightCoreVersion,
    chromiumRevision: metadata.revision,
    chromiumVersion: metadata.browserVersion,
  };
  const expected = {
    platform: environment.os.platform,
    architecture: environment.os.architecture,
    nodeVersion: environment.nodeVersion,
    playwrightCoreVersion: environment.playwrightCoreVersion,
    chromiumRevision: environment.chromium.revision,
    chromiumVersion: environment.chromium.version,
  };
  assert.deepEqual(
    actual,
    expected,
    `visual environment mismatch; expected ${JSON.stringify(expected)}, received ${JSON.stringify(actual)}`,
  );
  assert.equal(environment.headless, true);
  assert.equal(environment.deviceScaleFactor, 1);
  assert.equal(os.platform(), environment.os.platform);
  assert.equal(os.arch(), environment.os.architecture);
}

function parseMode(args) {
  if (args.length === 0) {
    return { capture: false, ciArtifact: false };
  }
  if (args.length === 1 && args[0] === "--capture") {
    return { capture: true, ciArtifact: false };
  }
  if (args.length === 1 && args[0] === "--ci-artifact") {
    return { capture: false, ciArtifact: true };
  }
  throw new Error(
    "Usage: node e2e/visual/run.mjs [--capture|--ci-artifact]",
  );
}

function createActualVisualFingerprint(metadata, runtime) {
  return {
    os: {
      platform: process.platform,
      architecture: process.arch,
      contract: `${os.version()} ${process.arch}`,
    },
    nodeVersion: process.versions.node,
    playwrightCoreVersion: metadata.playwrightCoreVersion,
    chromium: {
      revision: metadata.revision,
      version: metadata.browserVersion,
    },
    headless: true,
    deviceScaleFactor: runtime?.deviceScaleFactor ?? null,
    locale: runtime?.locale ?? null,
    timezoneId: runtime?.timezoneId ?? null,
    fonts:
      runtime?.fonts ??
      manifest.environment.fonts.map((name) => ({ name, ready: false })),
  };
}

function ciScenarioEvidence(summary) {
  return {
    id: summary.id,
    currentPng: path.posix.join("actual", `${summary.id}.png`),
    semanticAssertions: "passed",
  };
}

async function runVisualComparisonSelfTest() {
  await new Promise((resolve, reject) => {
    const child = spawn(
      process.execPath,
      [path.join(here, "self-test.mjs")],
      {
        cwd: desktopDir,
        stdio: "inherit",
        windowsHide: true,
        env: process.env,
      },
    );
    child.once("error", reject);
    child.once("exit", (code, signal) => {
      if (code === 0) {
        resolve();
      } else {
        reject(
          new Error(
            `visual comparator self-test failed (${signal ?? `exit ${code}`})`,
          ),
        );
      }
    });
  });
}

async function assertPortAvailable(targetPort) {
  await new Promise((resolve, reject) => {
    const probe = net.createServer();
    probe.unref();
    probe.once("error", () =>
      reject(new Error(`fixed visual port ${targetPort} is unavailable`)),
    );
    probe.listen(targetPort, "127.0.0.1", () => {
      probe.close((error) => (error ? reject(error) : resolve()));
    });
  });
}

async function pollUntil(label, timeoutMs, action) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await action()) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(`${label} did not become ready within ${timeoutMs}ms`);
}

async function stopServer(serverProcess) {
  if (serverProcess.exitCode !== null) return;
  serverProcess.kill();
  await Promise.race([
    new Promise((resolve) => serverProcess.once("exit", resolve)),
    new Promise((resolve) => setTimeout(resolve, 5_000)),
  ]);
  if (serverProcess.exitCode === null) serverProcess.kill("SIGKILL");
}
