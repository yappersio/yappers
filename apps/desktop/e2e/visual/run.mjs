import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { copyFile, mkdir, readFile, rm } from "node:fs/promises";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { installTauriMock, mockState } from "../product-shell-mock.mjs";
import {
  bundledChromiumMetadata,
  comparePngFiles,
  launchBundledChromium,
} from "./compare.mjs";
import {
  assertDeclaredVisualRoute,
  readVisualManifest,
  resolveDeclaredBaselinePath,
  resolveRegisteredVisualFixture,
} from "./manifest.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..", "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const reportDir = path.join(repoRoot, "target", "desktop-visual-report");
const actualDir = path.join(reportDir, "actual");
const comparisonDir = path.join(reportDir, "comparisons");
const manifestPath = path.join(here, "visual-baseline-manifest.json");
const stabilizeCss = await readFile(path.join(here, "stabilize.css"), "utf8");
const vite = path.join(desktopDir, "node_modules", "vite", "bin", "vite.js");
const port = 1437;
const origin = `http://127.0.0.1:${port}`;
const fixtureTimestamp = 1_784_900_900_000;
const capture = parseMode(process.argv.slice(2));
const manifest = await readVisualManifest(manifestPath);
const browserMetadata = bundledChromiumMetadata();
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
};

assert.equal(manifest.mode, "baseline", "visual manifest is not capture-ready");
assertEnvironment(manifest.environment, browserMetadata);
await assertPortAvailable(port);
await rm(reportDir, { recursive: true, force: true });
await mkdir(actualDir, { recursive: true });

const server = spawn(
  process.execPath,
  [vite, "--host", "127.0.0.1", "--port", String(port), "--strictPort"],
  { cwd: desktopDir, stdio: "ignore", windowsHide: true },
);
let browser = null;
const summaries = [];

try {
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
    if (capture) {
      await mkdir(path.dirname(baselinePath), { recursive: true });
      await copyFile(actualPath, baselinePath);
    } else {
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
} finally {
  await browser?.close().catch(() => undefined);
  await stopServer(server);
}

process.stdout.write(
  [
    `Visual ${capture ? "capture" : "comparison"} passed.`,
    ...summaries.map(
      ({ id, width, height, title }) =>
        `${id}: ${width}x${height} - ${title}`,
    ),
    capture ? `baselines: ${path.join(here, "baselines")}` : `report: ${reportDir}`,
    "",
  ].join("\n"),
);

async function renderScenario({ browser, scenario, actualPath }) {
  const fixture = resolveRegisteredVisualFixture(
    visualFixtures,
    scenario.fixture,
  );
  const state = fixture.createState();
  const context = await browser.newContext({
    viewport: scenario.viewport,
    deviceScaleFactor: manifest.environment.deviceScaleFactor,
    locale: manifest.environment.locale,
    timezoneId: manifest.environment.timezoneId,
    colorScheme: scenario.colorMode,
    reducedMotion: scenario.reducedMotion ? "reduce" : "no-preference",
  });
  await context.addInitScript(installTauriMock, state);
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
    await fixture.arrange(page);
    await page.addStyleTag({ content: stabilizeCss });
    await stabilizePage(page);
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
    return measurements;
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

async function stabilizePage(page) {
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
    () =>
      document.fonts.check('16px "Monda"') &&
      document.fonts.check('16px "Fira Code"') &&
      [...document.images].every((image) => image.complete),
  );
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
  assert.ok(result.visiblePixels > 0, `${scenario.id} rendered a blank page`);
  assert.ok(
    result.documentWidth <= result.viewportWidth + 1,
    `${scenario.id} overflowed horizontally: ${result.documentWidth}/${result.viewportWidth}`,
  );
  assert.equal(
    /Hub could not be opened|Diagnostic code:/u.test(result.text),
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
  if (args.length === 0) return false;
  if (args.length === 1 && args[0] === "--capture") return true;
  throw new Error("Usage: node e2e/visual/run.mjs [--capture]");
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
