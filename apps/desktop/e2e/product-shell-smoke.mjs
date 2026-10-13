import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdir, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { deflateSync } from "node:zlib";
import { chromium } from "playwright-core";
import { capturePrimitiveEvidence } from "./primitive-foundation-evidence.mjs";
import { runVisualSystemAudit } from "./visual-system-audit.mjs";
import {
  assertShellListeners,
  installTauriMock,
  mockState,
} from "./product-shell-mock.mjs";
import {
  captureRouteGateEvidence,
  navigateProductRouter,
  productRouterState,
} from "./shell-routing-evidence.mjs";
import { exerciseUtilityLayer } from "./utility-layer-evidence.mjs";
import {
  captureRecoveryEvidence,
  exerciseFeedback,
} from "./feedback-recovery-evidence.mjs";
import {
  captureLifecycleCleanup,
  exerciseAccessibilityModes,
} from "./accessibility-modes-evidence.mjs";
import { captureHomePeopleVisualEvidence } from "./home-people-visual-evidence.mjs";
const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const artifacts = process.env.HUB_UI_SHELL_ARTIFACTS
  ? path.resolve(repoRoot, process.env.HUB_UI_SHELL_ARTIFACTS)
  : path.join(repoRoot, "target", "desktop-ui-shell-smoke");
// This directory is recursively cleared below; keep both paths inside target.
const artifactsRelative = path.relative(path.join(repoRoot, "target"), artifacts);
assert.ok(
  artifactsRelative !== "" && !artifactsRelative.startsWith("..") && !path.isAbsolute(artifactsRelative),
  "UI shell artifacts must be a subdirectory of target",
);
const port = 1432;
const url = `http://127.0.0.1:${port}`;
const vite = path.join(desktopDir, "node_modules", "vite", "bin", "vite.js");
const server = spawn(process.execPath, [vite, "--host", "127.0.0.1", "--port", `${port}`, "--strictPort"], {
  cwd: desktopDir,
  stdio: "ignore",
  windowsHide: true,
});
let browser;
try {
  await waitForServer(url);
  await rm(artifacts, { recursive: true, force: true });
  await mkdir(artifacts, { recursive: true });
  await runVisualSystemAudit({ desktopDir, artifacts });
  browser = await launchBrowser();
  // Guard every context, including those opened by the evidence helpers,
  // before its first page or navigation. The fixture never needs the Internet.
  const newContext = browser.newContext.bind(browser);
  browser.newContext = async (options) => {
    const context = await newContext({ ...options, serviceWorkers: "block" });
    const loopback = (target) => ["127.0.0.1", "localhost", "[::1]"].includes(new URL(target).hostname);
    await context.route("**/*", (route) =>
      loopback(route.request().url()) ? route.continue() : route.abort("blockedbyclient"),
    );
    await context.routeWebSocket("**/*", (socket) => {
      if (loopback(socket.url())) socket.connectToServer();
      else socket.close();
    });
    return context;
  };
  const context = await browser.newContext({ locale: "en-US", viewport: { width: 1280, height: 800 } });
  await context.addInitScript(installTauriMock, mockState());
  const page = await context.newPage();
  const pageErrors = [];
  const externalRequests = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  page.on("request", (request) => {
    if (new URL(request.url()).origin !== url) externalRequests.push(request.url());
  });

  await page.goto(url);
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  assert.deepEqual(await productRouterState(page), {
    pathname: "/home",
    accountId: "a".repeat(64),
  });
  await page.evaluate(() => document.fonts.ready);
  await assertFoundationFonts(page);
  await assertLayout(page, "home desktop");
  await assertTruthfulHome(page);
  await page.screenshot({ path: path.join(artifacts, "home-1280.png") });
  await page.evaluate(() => {
    window.__HUB_TEST__.shellNode = document.querySelector(".product-shell");
  });
  await page
    .locator('.product-topbar [data-focus-origin="activity-trigger"]')
    .click();
  await page.getByRole("heading", { name: "Network activity" }).waitFor();
  assert.equal(
    await page.evaluate(
      () => window.__HUB_TEST__.shellNode === document.querySelector(".product-shell"),
    ),
    true,
    "Activity update remounted the product shell",
  );
  await page.getByRole("button", { name: "Close activity" }).click();
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  assert.equal(new URL(page.url()).pathname, "/", "memory routing changed the WebView URL");
  assert.deepEqual(await productRouterState(page), {
    pathname: "/people",
    accountId: "a".repeat(64),
  });
  const startupOrder = await page.evaluate(() => window.__HUB_TEST__.startupOrder());
  assert.ok(
    startupOrder.indexOf("listen") >= 0 &&
      startupOrder.indexOf("listen") < startupOrder.indexOf("get_app_snapshot"),
    `state listener must register before initial snapshot fetch: ${startupOrder.join(", ")}`,
  );
  assertShellListeners(
    await page.evaluate(() => window.__HUB_TEST__.listenerEventNames()),
    "people route after startup",
  );
  await assertLayout(page, "desktop");
  await page.screenshot({ path: path.join(artifacts, "people-1280.png") });
  await page.screenshot({
    path: path.join(artifacts, "shell-product-people-desktop.png"),
  });
  await exerciseMessageRouteEligibility(browser);
  await exerciseMessagesCanvasLifecycle(browser);
  await exerciseMessageDelivery(browser);
  await exerciseMessageControls(browser);
  await page.evaluate(() => {
    window.__HUB_TEST__.setProfile(
      "ÇĞİÖŞÜ çğıöşü — A deliberately long English profile fixture for clipping checks",
      8,
    );
    window.__HUB_TEST__.emitStateChanged(8);
  });
  await page.getByRole("link", { name: "Home", exact: true }).click();
  await page.getByText(/ÇĞİÖŞÜ çğıöşü/).waitFor();
  await assertNoTextClipping(page, "foundation desktop");
  await page.screenshot({ path: path.join(artifacts, "foundation-desktop.png") });
  await assertZoomLayout(page);

  await page.evaluate(() => {
    window.__HUB_TEST__.setProfile("New profile", 9);
    window.__HUB_TEST__.emitStateChanged(9);
  });
  await page.getByText("New profile", { exact: true }).waitFor();
  const fetchesBeforeRace = await page.evaluate(() => window.__HUB_TEST__.snapshotFetches());
  await page.evaluate(() => {
    window.__HUB_TEST__.holdNextSnapshot();
    window.__HUB_TEST__.setProfile("Race profile 10", 10);
    window.__HUB_TEST__.emitStateChanged(10);
    window.__HUB_TEST__.setProfile("Race profile 11", 11);
    window.__HUB_TEST__.emitStateChanged(11);
    window.__HUB_TEST__.releaseNextSnapshot();
  });
  await page.getByText("Race profile 11", { exact: true }).waitFor();
  assert.equal(
    await page.evaluate(() => window.__HUB_TEST__.snapshotFetches()),
    fetchesBeforeRace + 1,
    "nearby invalidations did not coalesce into one sufficient refresh",
  );
  await page.evaluate(() => window.__HUB_TEST__.setProfile("Old profile", 8));
  const refreshButton = page.getByRole("button", { name: "Refresh status" });
  await refreshButton.click();
  await page.waitForFunction(() => !document.querySelector('[aria-label="Refresh status"]')?.hasAttribute("disabled"));
  assert.equal(await page.getByText("Old profile", { exact: true }).count(), 0);
  await page.getByText("Race profile 11", { exact: true }).waitFor();

  await page.evaluate(() => window.__HUB_TEST__.failNext("get_app_snapshot"));
  await refreshButton.click();
  await page.getByRole("alert").filter({ hasText: "Status could not be refreshed." }).waitFor();
  await page.waitForFunction(() => !document.querySelector('[aria-label="Refresh status"]')?.hasAttribute("disabled"));
  await refreshButton.click();
  await page.getByText("Status could not be refreshed.", { exact: true }).waitFor({ state: "detached" });

  await page.getByRole("link", { name: "Devices", exact: true }).click();
  await page.getByRole("heading", { name: "Devices", exact: true }).waitFor();
  await assertLayout(page, "devices");
  await page.screenshot({ path: path.join(artifacts, "devices-1280.png") });
  await page.screenshot({
    path: path.join(artifacts, "shell-product-devices-desktop.png"),
  });

  await navigateProductRouter(page, -1);
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await navigateProductRouter(page, 1);
  await page.getByRole("heading", { name: "Devices", exact: true }).waitFor();
  await page.getByRole("link", { name: "People", exact: true }).click();
  const removedTarget = "9".repeat(64);
  await navigateProductRouter(page, `/people/${removedTarget}`, {
    state: { accountId: "a".repeat(64) },
  });
  await page
    .getByRole("heading", { name: "Destination unavailable" })
    .waitFor();
  assert.equal(
    (await page.locator("body").innerText()).includes(removedTarget),
    false,
    "unknown route leaked target identity",
  );
  await page.screenshot({
    path: path.join(artifacts, "shell-unknown-route-desktop.png"),
  });
  await page.screenshot({
    path: path.join(artifacts, "feedback-route-recovery.png"),
  });
  await page.setViewportSize({ width: 560, height: 700 });
  await page.screenshot({
    path: path.join(artifacts, "shell-unknown-route-compact.png"),
    fullPage: true,
  });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.getByRole("button", { name: "Return to People" }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  await exerciseAccessibilityModes({ page, artifacts });
  await exerciseUtilityLayer({ page, artifacts, assertFocused });
  await exerciseFeedback({ page, artifacts, assertFocused });

  await page.getByRole("link", { name: "Devices", exact: true }).click();
  await page.getByRole("heading", { name: "Devices", exact: true }).waitFor();
  const nextAccount = "z".repeat(64);
  await page.evaluate(
    ({ accountId }) => {
      window.__HUB_TEST__.setAccount(accountId, 13);
      window.__HUB_TEST__.emitStateChanged(13);
    },
    { accountId: nextAccount },
  );
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  assert.equal(
    await page
      .locator(".feedback-ribbon")
      .filter({ hasText: "Profile saved" })
      .count(),
    0,
    "feedback from the previous account crossed the account boundary",
  );
  await page.evaluate(async () => {
    const { feedbackStore } = await import(
      "/src/state/utility/feedbackStore.ts"
    );
    feedbackStore.getState().reset();
  });
  await navigateProductRouter(page, -1);
  await page.waitForFunction(
    async ({ accountId }) => {
      const { productRouter } = await import("/src/app/router/router.tsx");
      return (
        productRouter.state.location.pathname === "/home" &&
        productRouter.state.location.state?.accountId === accountId
      );
    },
    { accountId: nextAccount },
  );
  assert.deepEqual(await productRouterState(page), {
    pathname: "/home",
    accountId: nextAccount,
  });

  await page.setViewportSize({ width: 720, height: 1200 });
  await assertLayout(page, "compact");
  await assertTruthfulHome(page);
  await page.screenshot({
    path: path.join(artifacts, "home-720.png"),
    fullPage: true,
  });
  await page.setViewportSize({ width: 720, height: 520 });
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  await page.screenshot({ path: path.join(artifacts, "people-720.png") });
  await page.screenshot({
    path: path.join(artifacts, "shell-product-people-compact.png"),
  });
  await page.getByRole("link", { name: "Devices", exact: true }).click();
  await page.getByRole("heading", { name: "Devices", exact: true }).waitFor();
  await page.screenshot({
    path: path.join(artifacts, "shell-product-devices-compact.png"),
  });
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();

  await page.setViewportSize({ width: 560, height: 700 });
  await page.evaluate(() => {
    window.__HUB_TEST__.setProfile(
      "ÇĞİÖŞÜ çğıöşü — A deliberately long English profile fixture for clipping checks",
      14,
    );
    window.__HUB_TEST__.emitStateChanged(14);
  });
  await page.waitForFunction(async () => {
    const { canonicalStore } = await import(
      "/src/state/canonical/canonicalStore.ts"
    );
    return canonicalStore.getState().revision >= 14;
  });
  await assertLayout(page, "collapsed");
  await assertNoTextClipping(page, "foundation compact");
  await page.screenshot({ path: path.join(artifacts, "people-560.png"), fullPage: true });
  await page.screenshot({ path: path.join(artifacts, "foundation-compact.png"), fullPage: true });

  await page.setViewportSize({ width: 390, height: 844 });
  await assertLayout(page, "mobile");
  await page.getByRole("link", { name: "Home", exact: true }).click();
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await assertTruthfulHome(page);
  const compactHome = await page.evaluate(() => {
    const view = document.querySelector(".product-view");
    const spatial = document.querySelector(".identity-constellation-spatial");
    if (!(view instanceof HTMLElement) || !(spatial instanceof HTMLElement)) {
      return null;
    }
    return {
      viewClientHeight: view.clientHeight,
      viewScrollHeight: view.scrollHeight,
      spatialHeight: spatial.getBoundingClientRect().height,
    };
  });
  assert.ok(compactHome, "compact Home geometry missing");
  assert.ok(
    compactHome.spatialHeight <= 176,
    `compact Home orbit reserved ${compactHome.spatialHeight}px`,
  );
  assert.ok(
    compactHome.viewScrollHeight <= compactHome.viewClientHeight + 1,
    `compact Home triggered initial scroll: ${compactHome.viewScrollHeight}px / ${compactHome.viewClientHeight}px`,
  );
  assert.ok(
    await page.locator("#home-identity-title").evaluate((heading) => {
      const style = getComputedStyle(heading);
      const lineHeight = Number.parseFloat(style.lineHeight);
      return heading.getBoundingClientRect().height <= lineHeight * 2.1;
    }),
    "compact Home identity exceeded two lines",
  );
  await page.screenshot({ path: path.join(artifacts, "home-390.png"), fullPage: true });
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  assert.equal(
    await page
      .getByRole("tab")
      .evaluateAll((tabs) =>
        tabs.every((tab) => getComputedStyle(tab).whiteSpace === "nowrap"),
      ),
    true,
    "compact People tabs wrapped their labels",
  );
  assert.equal(
    await page.locator(".people-tabs").evaluate(
      (tabs) => tabs.scrollWidth <= tabs.clientWidth + 1,
    ),
    true,
    "compact People tabs clipped or required horizontal scrolling",
  );
  await page.screenshot({ path: path.join(artifacts, "people-390.png"), fullPage: true });

  await page.setViewportSize({ width: 1280, height: 800 });
  await page.emulateMedia({ forcedColors: "active" });
  await assertLayout(page, "forced colors");
  await page.screenshot({ path: path.join(artifacts, "foundation-forced-colors.png") });
  await page.emulateMedia({ forcedColors: "none" });
  await page.emulateMedia({ colorScheme: "light" });
  assert.equal(
    await page.evaluate(() => getComputedStyle(document.documentElement).colorScheme),
    "light",
    "system light theme did not activate",
  );
  await page.emulateMedia({ colorScheme: "dark" });

  assert.deepEqual(pageErrors, [], `page errors: ${pageErrors.join(" | ")}`);
  assert.deepEqual(externalRequests, [], `external runtime requests: ${externalRequests.join(" | ")}`);
  await context.close();

  const fallbackContext = await browser.newContext({ locale: "en-US", viewport: { width: 1280, height: 800 } });
  await fallbackContext.addInitScript(installTauriMock, mockState());
  await fallbackContext.route("**/*.woff2", (route) => route.abort());
  const fallbackPage = await fallbackContext.newPage();
  await fallbackPage.goto(url);
  await fallbackPage.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await assertLayout(fallbackPage, "font fallback");
  await assertNoTextClipping(fallbackPage, "font fallback");
  await fallbackContext.close();

  await captureDockEvidence({ browser, url, artifacts });
  await capturePeopleLibraryEvidence({ browser, url, artifacts });
  await captureHomePeopleVisualEvidence({ browser, url, artifacts });
  await captureRelationshipActionEvidence({ browser, url, artifacts });
  await captureFriendFlowEvidence({ browser, url, artifacts });
  await captureDevicesEvidence({ browser, url, artifacts });
  await captureGovernanceEvidence({ browser, url, artifacts });
  await captureActivityRevisionEvidence({ browser, url, artifacts });
  await captureActivityRouteEvidence({ browser, url, artifacts });
  await captureSettingsEvidence({ browser, url, artifacts });
  await captureContentContributionEvidence({ browser, url, artifacts });
  await exerciseExplicitMenuTriggers({ browser, url, artifacts });
  await capturePrimitiveEvidence({
    browser,
    url,
    artifacts,
    assertFocused,
  });
  await captureCommandEvidence({ browser, url, artifacts });
  await captureOpenIntentEvidence({ browser, url, artifacts });
  await captureSnapshotCoordinatorEvidence({ browser, url, artifacts });
  await captureRouteGateEvidence({ browser, url, artifacts });
  await captureRecoveryEvidence({ browser, url, artifacts });
  await captureOnboardingCinematicEvidence({ browser, url, artifacts });
  await captureLifecycleCleanup({ browser, url, artifacts });
} finally {
  await browser?.close();
  server.kill();
  await Promise.race([
    new Promise((resolve) => server.once("exit", resolve)),
    new Promise((resolve) => setTimeout(resolve, 2_000)),
  ]);
}

async function launchBrowser() {
  const attempts = [{ channel: "msedge" }, { channel: "chrome" }, {}];
  let lastError;
  for (const attempt of attempts) {
    try {
      return await chromium.launch({ ...attempt, headless: true });
    } catch (error) {
      lastError = error;
    }
  }
  throw lastError;
}

async function waitForServer(target) {
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    if (server.exitCode !== null) throw new Error(`Vite exited with ${server.exitCode}`);
    try {
      const response = await fetch(target);
      if (response.ok) return;
    } catch {
      // Server is still starting.
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error("Vite did not start");
}

async function exerciseExplicitMenuTriggers({ browser, url, artifacts }) {
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
    hasTouch: true,
  });
  const page = await context.newPage();
  await page.goto(new URL("/e2e/primitive-fixture.html", url).href);
  await page.getByRole("heading", { name: "Foundation primitives" }).waitFor();
  await page.evaluate(async () => {
    const { mountExplicitMenuTriggerFixture } = await import(
      "/src/test/HubPopoverFixture.tsx"
    );
    mountExplicitMenuTriggerFixture();
  });

  const iconTrigger = page.getByRole("button", { name: "Icon more", exact: true });
  const customTrigger = page.getByRole("button", {
    name: "Custom more",
    exact: true,
  });
  const popoverTrigger = page.getByRole("button", {
    name: "Interactive popover",
    exact: true,
  });
  const popoverOutside = page.getByRole("button", {
    name: "Popover outside",
    exact: true,
  });
  const emptyPopoverTrigger = page.getByRole("button", {
    name: "Empty popover",
    exact: true,
  });
  const emptyPopoverOutside = page.getByRole("button", {
    name: "Empty popover outside",
    exact: true,
  });
  await iconTrigger.waitFor();
  assert.equal(await iconTrigger.getAttribute("type"), "button");
  assert.equal(await iconTrigger.getAttribute("aria-haspopup"), "menu");
  assert.equal(await iconTrigger.getAttribute("aria-expanded"), "false");
  assert.equal(await iconTrigger.getAttribute("aria-controls"), null);
  assert.equal(await iconTrigger.locator("svg").count(), 1, "icon trigger lost its icon");
  assert.equal(
    await iconTrigger.evaluate((button) => button.classList.contains("hub-icon-button")),
    true,
    "icon trigger did not use HubIconButton",
  );
  assert.equal(await customTrigger.getAttribute("type"), "button");
  assert.equal(await customTrigger.getAttribute("aria-haspopup"), "menu");
  assert.equal(await customTrigger.getAttribute("aria-expanded"), "false");
  assert.equal(await customTrigger.getAttribute("aria-controls"), null);
  assert.equal(await customTrigger.getAttribute("data-custom-menu-trigger"), "");

  await iconTrigger.click();
  await page.getByRole("menu", { name: "Icon more", exact: true }).waitFor();
  await iconTrigger.click();
  await page.getByRole("menu", { name: "Icon more", exact: true }).waitFor({
    state: "detached",
  });
  assert.equal(await iconTrigger.getAttribute("aria-expanded"), "false");

  await iconTrigger.click();
  let menu = page.getByRole("menu", { name: "Icon more", exact: true });
  await menu.waitFor();
  assert.equal(await iconTrigger.getAttribute("aria-expanded"), "true");
  assert.equal(await iconTrigger.getAttribute("aria-controls"), await menu.getAttribute("id"));
  assert.equal(
    await menu.evaluate((element) => element.parentElement === document.body),
    true,
    "explicit menu did not render through the layer root",
  );
  await menu.getByRole("menuitem", { name: "Choose icon action" }).click();
  await menu.waitFor({ state: "detached" });
  assert.equal(await page.locator("[data-menu-result]").textContent(), "icon");
  assert.equal(
    await iconTrigger.evaluate((button) => document.activeElement === button),
    false,
    "menu action restored trigger focus instead of yielding",
  );

  await iconTrigger.click();
  await page.getByRole("menu", { name: "Icon more", exact: true }).waitFor();
  await page.locator("[data-menu-outside]").click();
  await page.getByRole("menu", { name: "Icon more", exact: true }).waitFor({
    state: "detached",
  });
  assert.equal(
    await iconTrigger.evaluate((button) => document.activeElement === button),
    false,
    "outside dismissal restored trigger focus",
  );

  for (const key of ["Enter", "Space"]) {
    await iconTrigger.focus();
    await page.keyboard.press(key);
    await page.getByRole("menu", { name: "Icon more", exact: true }).waitFor();
    await page.keyboard.press("Escape");
    await page.getByRole("menu", { name: "Icon more", exact: true }).waitFor({
      state: "detached",
    });
    await assertFocused(page, iconTrigger, `explicit menu native ${key}`);
  }

  await iconTrigger.tap();
  await page.getByRole("menu", { name: "Icon more", exact: true }).waitFor();
  await iconTrigger.tap();
  await page.getByRole("menu", { name: "Icon more", exact: true }).waitFor({
    state: "detached",
  });
  await iconTrigger.tap();
  await page.getByRole("menu", { name: "Icon more", exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await assertFocused(page, iconTrigger, "explicit menu touch Escape");

  await customTrigger.focus();
  await page.keyboard.press("ArrowDown");
  menu = page.getByRole("menu", { name: "Custom more", exact: true });
  await menu.waitFor();
  assert.equal(
    await menu
      .getByRole("menuitem", { name: "Choose custom action" })
      .evaluate((item) => document.activeElement === item),
    true,
    "ArrowDown did not focus first enabled menu action",
  );
  await page.keyboard.press("Escape");
  await assertFocused(page, customTrigger, "custom menu exact trigger ref");

  await customTrigger.click();
  menu = page.getByRole("menu", { name: "Custom more", exact: true });
  await menu.getByRole("menuitem", { name: "Choose async action" }).click();
  assert.equal(await menu.getAttribute("aria-busy"), "true");
  assert.equal(await menu.getByRole("menuitem").first().isDisabled(), true);
  await page.keyboard.press("Escape");
  await menu.waitFor({ state: "detached" });
  await assertFocused(page, customTrigger, "pending menu Escape");
  await page.evaluate(() => globalThis.__resolveExplicitMenuAction());
  assert.equal(
    await page.getByRole("menu", { name: "Custom more", exact: true }).count(),
    0,
    "settled stale async action reopened or retained its menu",
  );

  assert.equal(await popoverTrigger.getAttribute("type"), "button");
  assert.equal(await popoverTrigger.getAttribute("aria-haspopup"), "dialog");
  assert.equal(await popoverTrigger.getAttribute("aria-expanded"), "false");
  await popoverTrigger.focus();
  await page.keyboard.press("ArrowDown");
  let popover = page.getByRole("dialog", { name: "Interactive popover", exact: true });
  await popover.waitFor();
  assert.equal(await popoverTrigger.getAttribute("aria-controls"), await popover.getAttribute("id"));
  assert.equal(
    await popover.evaluate(
      (element) => element.parentElement?.parentElement === document.body,
    ),
    true,
    "interactive popover did not render through FloatingPortal",
  );
  const popoverInput = popover.locator("[data-popover-input]");
  await assertFocused(page, popoverInput, "interactive popover first control");
  await page.keyboard.press("Escape");
  await popover.waitFor({ state: "detached" });
  await assertFocused(page, popoverTrigger, "popover Escape exact trigger ref");

  await popoverTrigger.click();
  popover = page.getByRole("dialog", { name: "Interactive popover", exact: true });
  await popover.getByRole("button", { name: "Lock popover", exact: true }).click();
  assert.equal(await popover.getAttribute("aria-busy"), "true");
  await page.keyboard.press("Escape");
  assert.equal(await popover.count(), 1, "dismiss lock allowed Escape");
  await popoverOutside.click();
  assert.equal(await popover.count(), 1, "dismiss lock allowed outside pointer");
  const lockedChangeCount = await page.evaluate(() => globalThis.__popoverOpenChanges.length);
  await popoverTrigger.click();
  assert.equal(await popover.count(), 1, "dismiss lock allowed trigger close");
  assert.equal(
    await page.evaluate(() => globalThis.__popoverOpenChanges.length),
    lockedChangeCount,
    "blocked trigger close emitted an open-state edge",
  );
  await popover.getByRole("button", { name: "Close popover", exact: true }).click();
  assert.equal(await popover.count(), 1, "dismiss lock allowed content close");
  await popoverInput.focus();
  await page.keyboard.press("Shift+Tab");
  assert.equal(await popover.count(), 1, "locked reverse Tab dismissed popover");
  await assertFocused(page, popoverTrigger, "locked reverse Tab trigger boundary");
  await popover.getByRole("button", { name: "Close popover", exact: true }).focus();
  await page.keyboard.press("Tab");
  assert.equal(await popover.count(), 1, "locked forward Tab dismissed popover");
  await assertFocused(page, popoverOutside, "locked forward Tab natural target");
  await popover.getByRole("button", { name: "Unlock popover", exact: true }).click();
  await page.keyboard.press("Escape");
  await popover.waitFor({ state: "detached" });
  await assertFocused(page, popoverTrigger, "popover unlock Escape");

  await popoverTrigger.click();
  popover = page.getByRole("dialog", { name: "Interactive popover", exact: true });
  await popover.waitFor();
  await popoverOutside.click();
  await popover.waitFor({ state: "detached" });
  await assertFocused(page, popoverOutside, "popover outside pointer target");

  await popoverTrigger.click();
  popover = page.getByRole("dialog", { name: "Interactive popover", exact: true });
  await popover.waitFor();
  await assertFocused(page, popover.locator("[data-popover-input]"), "reopened popover input");
  await page.keyboard.press("Tab");
  assert.equal(
    await popover.getByRole("button", { name: "Lock popover", exact: true }).evaluate((button) => document.activeElement === button),
    true,
    "popover did not preserve native Tab order inside interactive content",
  );
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  await popover.waitFor({ state: "detached" });
  await assertFocused(page, popoverOutside, "popover forward Tab natural target");

  await popoverTrigger.click();
  popover = page.getByRole("dialog", { name: "Interactive popover", exact: true });
  await assertFocused(page, popover.locator("[data-popover-input]"), "reverse Tab popover input");
  await page.keyboard.press("Shift+Tab");
  await assertFocused(page, popoverTrigger, "popover reverse Tab trigger boundary");
  assert.equal(await popover.count(), 1, "reverse Tab dismissed non-modal popover");
  await page.keyboard.press("Escape");
  await popover.waitFor({ state: "detached" });

  const toggleChangeStart = await page.evaluate(() => globalThis.__popoverOpenChanges.length);
  await popoverTrigger.click();
  popover = page.getByRole("dialog", { name: "Interactive popover", exact: true });
  await assertFocused(page, popover.locator("[data-popover-input]"), "toggle popover input");
  await popoverTrigger.click();
  await popover.waitFor({ state: "detached" });
  assert.deepEqual(
    await page.evaluate((start) => globalThis.__popoverOpenChanges.slice(start), toggleChangeStart),
    [true, false],
    "trigger toggle did not emit one open and one close edge",
  );

  await popoverTrigger.click();
  popover = page.getByRole("dialog", { name: "Interactive popover", exact: true });
  await popover.getByRole("button", { name: "Close popover", exact: true }).click();
  await popover.waitFor({ state: "detached" });
  assert.equal(
    await popoverTrigger.evaluate((trigger) => document.activeElement === trigger),
    false,
    "preserve close forced focus to the trigger",
  );

  await popoverTrigger.click();
  popover = page.getByRole("dialog", { name: "Interactive popover", exact: true });
  await page.evaluate(() => globalThis.__setPopoverDisabled?.(true));
  await popover.waitFor({ state: "detached" });
  assert.equal(await popoverTrigger.isDisabled(), true, "disabled close left trigger enabled");
  assert.equal(
    await popoverTrigger.evaluate((trigger) => document.activeElement === trigger),
    false,
    "disabled close forced focus to the disabled trigger",
  );
  await page.evaluate(() => globalThis.__setPopoverDisabled?.(false));
  await page.waitForFunction(() => {
    const trigger = document.querySelector("[data-popover-trigger]");
    return trigger instanceof HTMLButtonElement && !trigger.disabled;
  });

  await popoverTrigger.click();
  popover = page.getByRole("dialog", { name: "Interactive popover", exact: true });
  await assertFocused(page, popover.locator("[data-popover-input]"), "ArrowDown setup input");
  await popoverTrigger.focus();
  await page.keyboard.press("ArrowDown");
  await assertFocused(page, popover.locator("[data-popover-input]"), "open popover ArrowDown");
  await page.keyboard.press("Escape");
  await popover.waitFor({ state: "detached" });
  await assertFocused(page, popoverTrigger, "ArrowDown popover Escape trigger");

  await emptyPopoverTrigger.focus();
  await page.keyboard.press("ArrowDown");
  let emptyPopover = page.getByRole("dialog", { name: "Empty popover", exact: true });
  await assertFocused(page, emptyPopover, "empty popover container focus");
  await page.keyboard.press("Tab");
  await emptyPopover.waitFor({ state: "detached" });
  await assertFocused(page, emptyPopoverOutside, "empty popover forward Tab target");

  await emptyPopoverTrigger.focus();
  await page.keyboard.press("ArrowDown");
  emptyPopover = page.getByRole("dialog", { name: "Empty popover", exact: true });
  await assertFocused(page, emptyPopover, "empty popover reverse setup");
  await page.keyboard.press("Shift+Tab");
  await assertFocused(page, emptyPopoverTrigger, "empty popover reverse Tab trigger");
  assert.equal(await emptyPopover.count(), 1, "empty reverse Tab dismissed non-modal popover");
  await page.keyboard.press("Escape");
  await emptyPopover.waitFor({ state: "detached" });
  await emptyPopoverTrigger.evaluate((button) => {
    const anchor = button.closest(".hub-popover-anchor");
    if (!(anchor instanceof HTMLElement)) throw new Error("empty popover anchor missing");
    anchor.hidden = true;
  });
  await emptyPopoverOutside.evaluate((button) => {
    button.hidden = true;
  });

  await page.evaluate(() => {
    document.documentElement.style.zoom = "2";
  });
  await iconTrigger.click();
  menu = page.getByRole("menu", { name: "Icon more", exact: true });
  await menu.waitFor();
  const bounds = await menu.evaluate((element) => {
    const rect = element.getBoundingClientRect();
    const viewport = window.visualViewport;
    return {
      position: getComputedStyle(element).position,
      left: rect.left,
      top: rect.top,
      right: rect.right,
      bottom: rect.bottom,
      viewportLeft: viewport?.offsetLeft ?? 0,
      viewportTop: viewport?.offsetTop ?? 0,
      viewportRight: (viewport?.offsetLeft ?? 0) + (viewport?.width ?? innerWidth),
      viewportBottom: (viewport?.offsetTop ?? 0) + (viewport?.height ?? innerHeight),
    };
  });
  assert.equal(bounds.position, "fixed", "explicit menu was not viewport anchored");
  assert.ok(bounds.left >= bounds.viewportLeft - 1, "200% menu overflowed left");
  assert.ok(bounds.top >= bounds.viewportTop - 1, "200% menu overflowed top");
  assert.ok(bounds.right <= bounds.viewportRight + 1, "200% menu overflowed right");
  assert.ok(bounds.bottom <= bounds.viewportBottom + 1, "200% menu overflowed bottom");
  await page.keyboard.press("Escape");
  await popoverTrigger.click();
  popover = page.getByRole("dialog", { name: "Interactive popover", exact: true });
  await popover.waitFor();
  const popoverBounds = await popover.evaluate((element) => {
    const rect = element.getBoundingClientRect();
    const viewport = window.visualViewport;
    return {
      position: getComputedStyle(element).position,
      left: rect.left,
      top: rect.top,
      right: rect.right,
      bottom: rect.bottom,
      viewportLeft: viewport?.offsetLeft ?? 0,
      viewportTop: viewport?.offsetTop ?? 0,
      viewportRight: (viewport?.offsetLeft ?? 0) + (viewport?.width ?? innerWidth),
      viewportBottom: (viewport?.offsetTop ?? 0) + (viewport?.height ?? innerHeight),
    };
  });
  assert.equal(popoverBounds.position, "fixed", "interactive popover was not viewport anchored");
  assert.ok(popoverBounds.left >= popoverBounds.viewportLeft - 1, "200% popover overflowed left");
  assert.ok(popoverBounds.top >= popoverBounds.viewportTop - 1, "200% popover overflowed top");
  assert.ok(popoverBounds.right <= popoverBounds.viewportRight + 1, "200% popover overflowed right");
  assert.ok(popoverBounds.bottom <= popoverBounds.viewportBottom + 1, "200% popover overflowed bottom");
  await page.keyboard.press("Escape");
  await page.evaluate(() => {
    document.documentElement.style.zoom = "";
  });

  await page.emulateMedia({ reducedMotion: "reduce" });
  await popoverTrigger.click();
  popover = page.getByRole("dialog", { name: "Interactive popover", exact: true });
  await popover.waitFor();
  assert.equal(
    await popover.evaluate((element) => getComputedStyle(element).transitionDuration),
    "0s",
    "reduced motion retained popover transition",
  );
  await page.keyboard.press("Escape");

  await page.emulateMedia({ forcedColors: "active" });
  await customTrigger.click();
  menu = page.getByRole("menu", { name: "Custom more", exact: true });
  await page.keyboard.press("ArrowDown");
  const forcedItem = menu.getByRole("menuitem").last();
  assert.equal(
    await forcedItem.evaluate((item) => getComputedStyle(item).forcedColorAdjust),
    "auto",
    "forced colors did not preserve native menu action colors",
  );
  assert.notEqual(
    await forcedItem.evaluate((item) => getComputedStyle(item).outlineStyle),
    "none",
    "forced colors removed menu action focus",
  );
  await page.screenshot({ path: path.join(artifacts, "menu-trigger-forced-colors.png") });
  await popoverTrigger.click();
  popover = page.getByRole("dialog", { name: "Interactive popover", exact: true });
  await popover.waitFor();
  assert.equal(
    await popover.evaluate((element) => getComputedStyle(element).forcedColorAdjust),
    "auto",
    "forced colors did not preserve native popover colors",
  );
  await page.keyboard.press("Escape");
  await context.close();
}

async function captureDockEvidence({ browser, url, artifacts }) {
  const accountA = "a".repeat(64);
  const accountB = "z".repeat(64);
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, mockState());
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await waitForLayoutAccount(page, accountA);
  await page.screenshot({
    path: path.join(artifacts, "home-device-governance.png"),
  });

  const firstDockEntity = page.locator(".dock-entity").nth(0);
  const secondDockEntity = page.locator(".dock-entity").nth(1);
  const firstDockTarget = firstDockEntity.locator(".dock-target");
  const targetBox = await firstDockTarget.boundingBox();
  assert.ok(targetBox, "Dock proximity target was not measurable");
  await page.mouse.move(
    targetBox.x + targetBox.width / 2,
    targetBox.y + targetBox.height / 2,
  );
  const proximityTransform = await firstDockTarget.evaluate(
    (element) => getComputedStyle(element).transform,
  );
  assert.equal(
    proximityTransform,
    "none",
    "Dock hover introduced forbidden geometry magnification",
  );
  await firstDockTarget.focus();
  await page.screenshot({
    path: path.join(artifacts, "dock-proximity-focus.png"),
  });

  const beforeDrag = await currentLayoutDocument(page);
  const dataTransfer = await page.evaluateHandle(() => new DataTransfer());
  const dockDevices = page.locator(".dock-entity[data-device-id]");
  const dragSourceEntity = dockDevices.nth(1);
  const dragTargetEntity = dockDevices.nth(0);
  const firstDragHandle = dragSourceEntity.locator(".dock-manage > summary");
  const secondDragHandle = dragTargetEntity.locator(".dock-manage > summary");
  await firstDragHandle.dispatchEvent("dragstart", { dataTransfer });
  const previewDocument = await currentLayoutDocument(page);
  assert.deepEqual(
    previewDocument.dock,
    beforeDrag.dock,
    "Dock drag preview changed canonical order before drop",
  );
  await page.screenshot({
    path: path.join(artifacts, "dock-drag-preview.png"),
  });
  await secondDragHandle.dispatchEvent("dragover", { dataTransfer });
  await secondDragHandle.dispatchEvent("drop", { dataTransfer });
  await page.waitForFunction(async (revision) => {
    const { uiLayoutStore } = await import(
      "/src/state/layout/uiLayoutStore.ts"
    );
    return (
      (uiLayoutStore.getState().document?.layoutRevision ?? -1) > revision
    );
  }, beforeDrag.layoutRevision);
  const afterDrop = await currentLayoutDocument(page);
  assert.notDeepEqual(
    afterDrop.dock.order,
    beforeDrag.dock.order,
    "Dock drop did not commit the previewed reorder",
  );
  await writeFile(
    path.join(artifacts, "dock-spatial-interaction-trace.json"),
    `${JSON.stringify(
      {
        proximityTransform,
        previewRevision: previewDocument.layoutRevision,
        committedRevision: afterDrop.layoutRevision,
        canonicalStableBeforeDrop:
          JSON.stringify(previewDocument.dock) === JSON.stringify(beforeDrag.dock),
      },
      null,
      2,
    )}\n`,
  );

  const manageLocalDevice = page.getByLabel("Manage This device", {
    exact: true,
  });
  await manageLocalDevice.focus();
  await page.keyboard.press("Enter");
  const moveToNewGroup = page.getByRole("menuitem", {
    name: "Move to new group",
    exact: true,
  });
  await moveToNewGroup.focus();
  await page.keyboard.press("Enter");
  await page.getByLabel("New group group", { exact: true }).waitFor();
  const dockFolderSummary = page.getByLabel("New group group", { exact: true });
  await dockFolderSummary.focus();
  await page.keyboard.press("Shift+F10");
  await page
    .getByRole("menuitem", { name: "Rename New group", exact: true })
    .click();
  await page.getByRole("dialog").getByLabel("Group name", { exact: true }).fill("Friends");
  await page.getByRole("dialog").getByRole("button", { name: "Save group name", exact: true }).click();
  const renamedFolder = page.getByLabel("Friends group", { exact: true });
  await renamedFolder.waitFor();
  await page.waitForFunction(
    (label) => document.activeElement?.getAttribute("aria-label") === label,
    "Friends group",
  );
  assert.equal(
    await page.locator(".dock-folder-popover .dock-folder-rename").count(),
    0,
    "Dock folder retained its inline rename form",
  );
  await renamedFolder.click();
  const folderMore = page.getByLabel("Actions for Friends", { exact: true });
  await folderMore.click();
  const renameFromMore = page.getByRole("menuitem", {
    name: "Rename Friends",
    exact: true,
  });
  await renameFromMore.waitFor();
  await renameFromMore.press("Escape");
  await page.screenshot({
    path: path.join(artifacts, "dock-folder-keyboard.png"),
  });
  const accountADocument = await currentLayoutDocument(page);

  await page.evaluate(
    ({ accountId }) => {
      window.__HUB_TEST__.setAccount(accountId, 8);
      window.__HUB_TEST__.emitStateChanged(8);
    },
    { accountId: accountB },
  );
  await waitForLayoutAccount(page, accountB);
  const accountBDocument = await currentLayoutDocument(page);
  assert.deepEqual(
    Object.keys(accountBDocument.dock.folders),
    [],
    "new account inherited another account's Dock folders",
  );

  await page.evaluate(
    ({ accountId }) => {
      window.__HUB_TEST__.setAccount(accountId, 9);
      window.__HUB_TEST__.emitStateChanged(9);
    },
    { accountId: accountA },
  );
  await waitForLayoutAccount(page, accountA);
  const restoredAccountADocument = await currentLayoutDocument(page);
  assert.deepEqual(
    restoredAccountADocument.dock,
    accountADocument.dock,
    "returning to account A did not restore its Dock layout",
  );

  await writeFile(
    path.join(artifacts, "dock-account-switch-persistence.json"),
    `${JSON.stringify(
      {
        sequence: [accountA, accountB, accountA],
        accountA: accountADocument.dock,
        accountB: accountBDocument.dock,
        restoredAccountA: restoredAccountADocument.dock,
      },
      null,
      2,
    )}\n`,
  );

  await page.setViewportSize({ width: 390, height: 844 });
  const moreDockItems = page.getByLabel("More Dock items", {
    exact: true,
  });
  await moreDockItems.waitFor();
  await moreDockItems.click();
  const dockOverflow = page.locator(".dock-overflow");
  assert.equal(
    await dockOverflow.getAttribute("open"),
    "",
    "Dock overflow did not open",
  );
  await page.screenshot({
    path: path.join(artifacts, "dock-compact-overflow.png"),
    fullPage: true,
  });
  await page
    .locator(".home-surface")
    .dispatchEvent("pointerdown", { pointerType: "mouse" });
  assert.equal(
    await dockOverflow.getAttribute("open"),
    null,
    "Dock overflow remained open after outside pointerdown",
  );
  await context.close();
}

async function captureOnboardingCinematicEvidence({
  browser,
  url,
  artifacts,
}) {
  const readyState = mockState();
  readyState.handoffMode = "normal";
  const readyContext = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await readyContext.addInitScript(installTauriMock, readyState);
  const readyPage = await readyContext.newPage();
  await readyPage.goto(url);
  await readyPage.getByRole("heading", { name: "Home", exact: true }).waitFor();
  assert.equal(
    await readyPage.locator(".onboarding-handoff").count(),
    0,
    "an existing ready account replayed the onboarding teleport",
  );
  await readyContext.close();

  const runs = [];
  const modeArtifacts = [];
  for (const requestedMode of ["normal", "reduced", "failure"]) {
    const state = mockState();
    state.handoffMode = "normal";
    state.snapshot.account = { state: "uninitialized", pairing: null };
    state.snapshot.backend.network.state = "waiting_for_account";
    const context = await browser.newContext({
      locale: "en-US",
      viewport:
        requestedMode === "failure"
          ? { width: 560, height: 700 }
          : { width: 1600, height: 900 },
      reducedMotion: requestedMode === "reduced" ? "reduce" : "no-preference",
    });
    if (requestedMode === "failure") {
      await context.addInitScript(() => {
        Object.defineProperty(HTMLMediaElement.prototype, "play", {
          configurable: true,
          value: () => Promise.reject(new Error("media disabled by test")),
        });
        Object.defineProperty(HTMLCanvasElement.prototype, "getContext", {
          configurable: true,
          value: () => null,
        });
      });
    }
    await context.addInitScript(installTauriMock, state);
    await context.addInitScript(() => {
      let hidden = false;
      Object.defineProperty(document, "hidden", {
        configurable: true,
        get: () => hidden,
      });
      window.__HUB_HANDOFF_TRACE__ = [];
      window.__setHubTestHidden = (next) => {
        hidden = next;
        document.dispatchEvent(new Event("visibilitychange"));
      };
      window.addEventListener("hub:onboarding-handoff", (event) => {
        window.__HUB_HANDOFF_TRACE__.push(structuredClone(event.detail));
      });
      window.addEventListener("hub:visual-lifecycle", (event) => {
        window.__HUB_HANDOFF_TRACE__.push(structuredClone(event.detail));
      });
    });
    const page = await context.newPage();
    await page.goto(url);
    await page.getByRole("button", { name: "Import with seed" }).click();
    await page
      .getByLabel("Word 1", { exact: true })
      .fill(
        "restorea restoreb restorec restored restoree restoref restoreg restoreh restorei restorej restorek restorel",
      );
    await page.getByRole("button", { name: "Import", exact: true }).click();
    await page
      .getByRole("heading", { name: "Your Yappers is ready", exact: true })
      .waitFor();
    await assertNoTextClipping(page, `onboarding finalization ${requestedMode}`);
    await page.screenshot({
      path: path.join(
        artifacts,
        `onboarding-finalization-${requestedMode}.png`,
      ),
    });
    await page.getByRole("button", { name: "Enter Yappers", exact: true }).click();
    const handoff = page.locator(".onboarding-handoff");
    await handoff.waitFor();
    const shell = page.locator(".product-shell");
    await shell.waitFor();
    await shell.evaluate((element) => {
      window.__HUB_TEST__.handoffShell = element;
    });

    if (requestedMode === "normal") {
      try {
        await page.waitForFunction(
          () =>
            document.querySelector(".onboarding-handoff")?.getAttribute(
              "data-handoff-phase",
            ) === "playing" &&
            (document.querySelector(".onboarding-handoff-video")?.currentTime ??
              0) > 0,
          undefined,
          { timeout: 8_000 },
        );
      } catch {
        const diagnostic = await page.evaluate(() => {
          const video = document.querySelector(".onboarding-handoff-video");
          return {
            handoffPhase: document
              .querySelector(".onboarding-handoff")
              ?.getAttribute("data-handoff-phase"),
            trace: window.__HUB_HANDOFF_TRACE__,
            video: video
              ? {
                  currentTime: video.currentTime,
                  duration: video.duration,
                  error: video.error?.code ?? null,
                  networkState: video.networkState,
                  paused: video.paused,
                  readyState: video.readyState,
                }
              : null,
          };
        });
        assert.fail(
          `normal onboarding handoff never presented decoded video: ${JSON.stringify(diagnostic)}`,
        );
      }
      modeArtifacts.push(await page.screenshot({
        path: path.join(artifacts, "onboarding-handoff-normal-warp.png"),
      }));
      const framesBeforeHidden = Number(
        await page.locator(".onboarding-clouds").getAttribute(
          "data-cloud-frames",
        ),
      );
      await page.evaluate(() => window.__setHubTestHidden(true));
      await page.waitForFunction(
        () =>
          document.querySelector(".onboarding-clouds")?.getAttribute(
            "data-clouds-status",
          ) === "paused" &&
          document.querySelector(".onboarding-handoff-video")?.paused,
      );
      const framesWhileHidden = Number(
        await page.locator(".onboarding-clouds").getAttribute(
          "data-cloud-frames",
        ),
      );
      await page.evaluate(() => window.__setHubTestHidden(false));
      await page.waitForFunction(
        () =>
          document.querySelector(".onboarding-clouds")?.getAttribute(
            "data-clouds-status",
          ) === "running",
      );
      assert.ok(
        framesWhileHidden <= framesBeforeHidden + 2,
        "hidden onboarding Clouds kept rendering frames",
      );
    } else if (requestedMode === "reduced") {
      assert.equal(
        await page.locator(".onboarding-handoff-video").count(),
        0,
        "reduced handoff mounted video decode",
      );
      modeArtifacts.push(await page.screenshot({
        path: path.join(
          artifacts,
          `onboarding-handoff-${requestedMode}-tokyo.png`,
        ),
      }));
    } else {
      assert.equal(
        await page.locator(".onboarding-handoff-video").count(),
        1,
        "forced media failure did not exercise the production video path",
      );
      assert.equal(
        await page.locator(".onboarding-clouds").getAttribute(
          "data-clouds-status",
        ),
        "fallback",
        "forced canvas failure did not exercise the static atmosphere path",
      );
    }

    await page.waitForFunction(
      () =>
        document.querySelector(".onboarding-handoff")?.getAttribute(
          "data-handoff-phase",
        ) === "istanbul",
    );
    const landingArtifact = await page.screenshot({
      path: path.join(
        artifacts,
        `onboarding-handoff-${requestedMode}-istanbul.png`,
      ),
    });
    if (requestedMode === "failure") modeArtifacts.push(landingArtifact);
    await handoff.waitFor({ state: "detached" });
    assert.equal(
      await page.evaluate(
        () =>
          window.__HUB_TEST__.handoffShell ===
          document.querySelector(".product-shell"),
      ),
      true,
      `${requestedMode} handoff remounted resting shell`,
    );
    const trace = await page.evaluate(() =>
      structuredClone(window.__HUB_HANDOFF_TRACE__),
    );
    const istanbul = trace.find((entry) => entry.phase === "istanbul");
    const fading = trace.find((entry) => entry.phase === "fading");
    assert.ok(istanbul && fading, `${requestedMode} handoff trace incomplete`);
    assert.ok(
      fading.at - istanbul.at >= 450 &&
        fading.at - istanbul.at <= 900,
      `${requestedMode} Istanbul hold was outside bounded timing`,
    );
    assert.ok(
      trace.some(
        (entry) =>
          entry.owner === "onboarding-handoff" &&
          entry.state === "disposed",
      ),
      `${requestedMode} handoff did not dispose media resources`,
    );
    runs.push({ requestedMode, trace });
    await context.close();
  }

  assert.ok(
    !modeArtifacts[0].equals(modeArtifacts[1]) &&
      !modeArtifacts[0].equals(modeArtifacts[2]) &&
      !modeArtifacts[1].equals(modeArtifacts[2]),
    "normal, reduced, and media-failure handoff artifacts were identical",
  );
  await writeFile(
    path.join(artifacts, "onboarding-handoff-lifecycle-trace.json"),
    `${JSON.stringify(runs, null, 2)}\n`,
  );
}

async function capturePeopleLibraryEvidence({ browser, url, artifacts }) {
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, mockState());
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();

  await page.getByRole("tab", { name: /^Pending / }).click();
  const pendingSection = page.locator('[data-contact-state="pending"]');
  const pendingText = await pendingSection.innerText();
  assert.equal(
    pendingText.includes("Pending private about"),
    false,
    "pending row exposed profile about text",
  );
  assert.equal(
    pendingText.includes("Pending private status"),
    false,
    "pending row exposed profile status text",
  );
  assert.equal(await page.getByRole("button", { name: "Accept Mert" }).count(), 1);
  assert.equal(await page.getByRole("button", { name: "Ignore Mert" }).count(), 0);
  assert.equal(await page.getByRole("button", { name: "Block Mert" }).count(), 0);
  assert.equal(await page.getByRole("button", { name: "More actions for Mert" }).count(), 1);
  assert.equal(await page.getByRole("button", { name: "Accept Ada" }).count(), 0);
  assert.equal(await page.getByRole("button", { name: "Ignore Ada" }).count(), 0);
  await page.getByRole("tab", { name: /^Accepted / }).click();
  assert.equal(await page.getByRole("button", { name: "Block Ada" }).count(), 0);
  assert.equal(await page.getByRole("button", { name: "More actions for Ada" }).count(), 1);

  const fetchesBeforeSearch = await page.evaluate(
    () => window.__HUB_TEST__.snapshotFetches(),
  );
  const search = page.getByRole("searchbox", {
    name: "Search people",
    exact: true,
  });
  await search.focus();
  await page.keyboard.type("Ada");
  await page
    .locator('[data-contact-state="accepted"]')
    .getByText("Ada", { exact: true })
    .waitFor();
  assert.equal(
    await page.locator('[data-contact-state="ignored"]').count(),
    0,
    "local search included ignored contacts by default",
  );
  assert.equal(
    await page.locator('[data-contact-state="blocked"]').count(),
    0,
    "local search included blocked contacts by default",
  );
  assert.equal(
    await page.evaluate(() => window.__HUB_TEST__.snapshotFetches()),
    fetchesBeforeSearch,
    "local People search queried the backend",
  );
  await page.getByRole("link", { name: "Home", exact: true }).click();
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  assert.equal(
    await page
      .getByRole("searchbox", { name: "Search people", exact: true })
      .inputValue(),
    "",
    "People search persisted after the route unmounted",
  );

  await page.getByRole("tab", { name: /^Ignored / }).focus();
  await page.keyboard.press("Enter");
  await page.locator('[data-contact-state="ignored"]').waitFor();
  assert.equal(
    await page
      .locator('[data-contact-state="ignored"] .contact-avatar')
      .getAttribute("data-avatar-source"),
    "neutral",
    "profile metadata implied avatar bytes that were not loaded",
  );

  await page.evaluate(() => {
    window.__HUB_TEST__.setContacts(
      [
        {
          accountId: "b".repeat(64),
          state: "accepted",
          requestId: null,
          canAccept: false,
          canIgnore: false,
          canBlock: true,
          profile: {
            displayName: "Ada",
            about: "Distributed systems",
            status: "Ready",
            hasAvatar: false,
            revision: 3,
          },
        },
        {
          accountId: "e".repeat(64),
          state: "accepted",
          requestId: null,
          canAccept: false,
          canIgnore: false,
          canBlock: true,
          profile: {
            displayName: "Ada",
            about: null,
            status: null,
            hasAvatar: false,
            revision: 2,
          },
        },
        {
          accountId: "c".repeat(64),
          state: "pending",
          requestId: "opaque-request",
          canAccept: true,
          canIgnore: true,
          canBlock: true,
          profile: {
            displayName: "Mert",
            about: "Still private",
            status: "Still private",
            hasAvatar: false,
            revision: 1,
          },
        },
      ],
      12,
    );
    window.__HUB_TEST__.emitStateChanged(12);
  });
  await page.waitForFunction(async () => {
    const { canonicalStore } = await import(
      "/src/state/canonical/canonicalStore.ts"
    );
    return canonicalStore.getState().revision >= 12;
  });
  await page.getByRole("tab", { name: /^Accepted / }).click();
  assert.equal(
    await page.locator('[data-contact-state="accepted"] .contact-name code').count(),
    2,
    "duplicate display names did not expose shortened stable identities",
  );
  await page.screenshot({
    path: path.join(artifacts, "people-duplicate-names.png"),
  });
  await context.close();
}

async function captureDevicesEvidence({ browser, url, artifacts }) {
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, mockState());
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("link", { name: "Devices", exact: true }).click();
  await page.getByRole("heading", { name: "Devices", exact: true }).waitFor();

  const local = {
    deviceId: "d".repeat(64),
    deviceGeneration: 1,
    status: "active",
    isLocal: true,
    irohEndpointId: "e".repeat(64),
  };
  await page.evaluate(
    ({ devices }) => {
      window.__HUB_TEST__.setDevices(devices, 20, "manifest-one");
      window.__HUB_TEST__.emitStateChanged(20);
    },
    { devices: [local] },
  );
  await page.getByRole("button", { name: /Open This device/ }).first().waitFor();
  assert.match(
    await page
      .locator(".devices-route > .hub-visually-hidden[role='status']")
      .innerText(),
    /1 active/u,
    "Devices did not expose the canonical active count to assistive technology",
  );
  assert.equal(
    await page.locator(".devices-state-summary").count(),
    0,
    "Devices rendered the removed duplicate metrics strip",
  );
  assert.equal(
    await page.getByRole("button", { name: /Open This device/ }).count(),
    2,
    "field and ledger must expose the same single canonical device",
  );
  await page.screenshot({
    path: path.join(artifacts, "devices-one.png"),
  });

  const devices = [
    local,
    {
      deviceId: "1".repeat(64),
      deviceGeneration: 2,
      status: "active",
      isLocal: false,
      irohEndpointId: "2".repeat(64),
    },
    {
      deviceId: "3".repeat(64),
      deviceGeneration: 3,
      status: "inactive",
      isLocal: false,
      irohEndpointId: null,
    },
    {
      deviceId: "4".repeat(64),
      deviceGeneration: 4,
      status: "conflict",
      isLocal: false,
      irohEndpointId: "5".repeat(64),
    },
    {
      deviceId: "6".repeat(64),
      deviceGeneration: 5,
      status: "revoked",
      isLocal: false,
      irohEndpointId: null,
    },
  ];
  await page.evaluate(
    ({ nextDevices }) => {
      window.__HUB_TEST__.setDevices(nextDevices, 21, "manifest-all-states");
      window.__HUB_TEST__.emitStateChanged(21);
    },
    { nextDevices: devices },
  );
  await page.waitForFunction(() =>
    document
      .querySelector(".devices-route > .hub-visually-hidden[role='status']")
      ?.textContent?.includes("1 revoked"),
  );
  for (const label of ["Active", "Inactive", "Needs attention", "Revoked"]) {
    assert.ok(
      (await page.getByText(label, { exact: true }).count()) >= 2,
      `${label} missing from field or ledger`,
    );
  }
  const routeText = await page.locator(".devices-route").innerText();
  for (const forbidden of [
    "online now",
    "last seen",
    "windows 11",
    "macos",
    "istanbul",
    "trust score",
    "fully synchronized",
  ]) {
    assert.equal(
      routeText.toLowerCase().includes(forbidden),
      false,
      `Devices inferred unsupported ${forbidden} state`,
    );
  }
  await page.screenshot({
    path: path.join(artifacts, "devices-many-all-states.png"),
  });

  const activeRemote = page
    .locator(".device-ledger-list button")
    .filter({ hasText: "Generation 2" });
  await activeRemote.focus();
  await page.keyboard.press("Enter");
  const inspector = page.locator('[data-utility-kind="device-detail"]');
  await inspector.waitFor({ state: "attached" });
  await page.locator(".device-inspector").waitFor();
  const firstSession = await inspector.getAttribute("data-utility-session");
  await page.getByRole("button", { name: "Close device details" }).focus();
  await page.evaluate(async () => {
    const { utilityStore } = await import(
      "/src/state/utility/utilityStore.ts"
    );
    utilityStore.getState().openInspector({
      kind: "device-detail",
      target: { deviceId: "3".repeat(64), deviceGeneration: 3 },
      origin: "device-trigger",
    });
  });
  await page.waitForFunction(
    () =>
      document
        .querySelector('[data-utility-kind="device-detail"]')
        ?.getAttribute("data-utility-target") ===
      `${"3".repeat(64)}:3`,
  );
  assert.equal(
    await page.locator('[data-utility-kind="device-detail"]').count(),
    1,
    "retarget spawned a second device inspector",
  );
  assert.notEqual(
    await inspector.getAttribute("data-utility-session"),
    firstSession,
    "retarget reused the old request generation",
  );
  assert.equal(
    await page.getByRole("button", { name: "Close device details" }).evaluate(
      (element) => element === document.activeElement,
    ),
    true,
    "retarget moved focus out of the shared inspector",
  );
  await page.screenshot({
    path: path.join(artifacts, "devices-retarget.png"),
  });

  await page.evaluate(
    ({ nextDevices }) => {
      window.__HUB_TEST__.setDevices(nextDevices, 22, "manifest-removed");
      window.__HUB_TEST__.emitStateChanged(22);
    },
    { nextDevices: devices.filter((device) => device.deviceId !== "3".repeat(64)) },
  );
  await page.getByText("Device no longer projected", { exact: true }).waitFor();

  await page.getByRole("button", { name: "Close device details" }).click();
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({
    path: path.join(artifacts, "devices-compact.png"),
    fullPage: true,
  });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.emulateMedia({ forcedColors: "active", reducedMotion: "reduce" });
  await page.screenshot({
    path: path.join(artifacts, "devices-forced-colors-reduced-motion.png"),
  });
  await context.close();
  await captureDeviceOrbitOverflow({ browser, url, artifacts });
}

async function captureDeviceOrbitOverflow({ browser, url, artifacts }) {
  const state = mockState();
  const local = state.snapshot.account.devices.items[0];
  const statuses = [
    "active",
    "inactive",
    "conflict",
    "active",
    "inactive",
    "active",
    "conflict",
  ];
  state.snapshot.account.devices.items = [
    local,
    ...statuses.map((status, index) => ({
      deviceId: `${index + 1}`.repeat(64),
      deviceGeneration: index + 2,
      status,
      isLocal: false,
      irohEndpointId: index % 2 === 0 ? `${index + 2}`.repeat(64) : null,
    })),
  ];
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1440, height: 900 },
  });
  await context.addInitScript(installVisibilityTestControl);
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  const visibilityListenersBeforeOrbit = (
    await page.evaluate(() => window.__HUB_TEST__.resources())
  ).documentVisibilitychange;
  await page.getByRole("link", { name: "Devices", exact: true }).click();
  await page.getByRole("heading", { name: "Devices", exact: true }).waitFor();
  const orbit = page.locator(".hub-orbit");
  assert.equal(await orbit.getAttribute("data-orbit-count"), "6");
  assert.equal(
    (await page.evaluate(() => window.__HUB_TEST__.resources()))
      .documentVisibilitychange,
    visibilityListenersBeforeOrbit,
    "route transition leaked a visibility listener",
  );
  await page.evaluate(() => window.__setHubVisualHidden(true));
  await page.locator('.hub-orbit[data-motion-paused="hidden"]').waitFor();
  assert.equal(
    await page
      .locator(".hub-orbit-track")
      .evaluate((element) => getComputedStyle(element).animationPlayState),
    "paused",
    "device orbit did not pause while document was hidden",
  );
  await page.evaluate(() => window.__setHubVisualHidden(false));
  const more = page.getByRole("button", { name: /\+2 more/ });
  await orbit.hover({ position: { x: 12, y: 12 } });
  assert.equal(
    await page
      .locator(".hub-orbit-track")
      .evaluate((element) => getComputedStyle(element).animationPlayState),
    "paused",
    "device orbit did not pause on hover",
  );
  const firstOrb = page.locator(".device-field-orb").first();
  await firstOrb.hover();
  await page.waitForFunction(
    () =>
      getComputedStyle(
        document.querySelector(".device-field-orb .device-field-tooltip"),
      ).opacity === "1",
  );
  assert.equal(
    await firstOrb
      .locator(".device-field-tooltip")
      .evaluate((element) => getComputedStyle(element).opacity),
    "1",
    "device orbit hover did not reveal its detail tooltip",
  );
  assert.equal(
    await firstOrb.evaluate((orb) => {
      const item = orb.closest(".hub-orbit-item");
      if (!(item instanceof HTMLElement)) return false;
      const itemLayer = Number.parseInt(getComputedStyle(item).zIndex, 10);
      return [...item.parentElement.children]
        .filter((sibling) => sibling !== item)
        .every((sibling) => {
          const siblingLayer = Number.parseInt(
            getComputedStyle(sibling).zIndex,
            10,
          );
          return Number.isFinite(itemLayer) && itemLayer > siblingLayer;
        });
    }),
    true,
    "device orbit tooltip rendered below another orbit layer",
  );
  await page.screenshot({
    path: path.join(artifacts, "devices-orbit-tooltip.png"),
  });
  await more.focus();
  assert.equal(
    await page
      .locator(".hub-orbit-track")
      .evaluate((element) => getComputedStyle(element).animationPlayState),
    "paused",
    "device orbit did not pause for keyboard focus",
  );
  await more.click();
  const fullListCount = await page
    .locator("#device-field-all-devices .device-field-node")
    .count();
  assert.equal(
    fullListCount,
    8,
    "device overflow did not expose the full canonical list",
  );
  assert.equal(
    await page.locator(".devices-route canvas").count(),
    0,
    "device orbit activated an unapproved canvas/GPU path",
  );
  await page.mouse.move(1400, 80);
  await page.evaluate(() => {
    if (document.activeElement instanceof HTMLElement) {
      document.activeElement.blur();
    }
  });
  await page.waitForFunction(() =>
    [...document.querySelectorAll(".device-field-tooltip")].every(
      (element) => getComputedStyle(element).opacity === "0",
    ),
  );
  await page.screenshot({
    path: path.join(artifacts, "devices-orbit-overflow-open.png"),
    fullPage: true,
  });
  await page.locator("#device-field-all-devices").scrollIntoViewIfNeeded();
  await page.screenshot({
    path: path.join(artifacts, "devices-orbit-overflow-list.png"),
  });
  await writeFile(
    path.join(artifacts, "devices-orbit-trace.json"),
    `${JSON.stringify(
      {
        source: "animata-orbiting-items-mit-adaptation",
        renderingPath: "dom-css",
        gpuGateActivated: false,
        orbitItemCap: 6,
        overflowCount: 2,
        fullCanonicalListCount: fullListCount,
        pausesOnHover: true,
        pausesOnFocus: true,
        pausesWhenHidden: true,
        tooltipOnHover: true,
        visibilityListenerDisposed: true,
      },
      null,
      2,
    )}\n`,
  );
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  assert.equal(
    (await page.evaluate(() => window.__HUB_TEST__.resources()))
      .documentVisibilitychange,
    visibilityListenersBeforeOrbit - 1,
    "device orbit visibility listener survived route unmount",
  );
  await context.close();
}

async function captureGovernanceEvidence({ browser, url, artifacts }) {
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, mockState());
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("link", { name: "Devices", exact: true }).click();
  await page.getByRole("heading", { name: "Devices", exact: true }).waitFor();

  await page.evaluate(() => {
    window.__HUB_TEST__.setAdmin(false, 20);
    window.__HUB_TEST__.emitStateChanged(20);
  });
  const enableAdmin = page.getByRole("button", {
    name: "Enable administration",
    exact: true,
  });
  await enableAdmin.waitFor();
  await enableAdmin.focus();
  await page.keyboard.press("Enter");
  const seedInput = page.getByLabel("Seed words", { exact: true });
  const rejectedSeed = "abandon abandon abandon abandon";
  await seedInput.fill(rejectedSeed);
  await page.evaluate(() =>
    window.__HUB_TEST__.failNext(
      "enable_device_admin",
      "root_seed_mismatch",
    ),
  );
  await page
    .getByRole("button", { name: "Enable administration", exact: true })
    .last()
    .click();
  await page.getByRole("alert").filter({ hasText: "root_seed_mismatch" }).waitFor();
  assert.equal(await seedInput.inputValue(), "", "admin seed remained after settlement");
  await assertSecretAbsent(page, rejectedSeed, "admin seed");
  await page.screenshot({
    path: path.join(artifacts, "devices-admin-error.png"),
  });
  const abandonedSeed = "legal winner thank year wave sausage";
  await seedInput.fill(abandonedSeed);
  await page
    .locator(".device-governance-modal .dialog-title-row")
    .getByRole("button", { name: "Close", exact: true })
    .click();
  await assertSecretAbsent(page, abandonedSeed, "abandoned admin seed");

  await page.evaluate(() => {
    window.__HUB_TEST__.setAdmin(true, 21);
    window.__HUB_TEST__.emitStateChanged(21);
  });
  await page.getByRole("button", { name: "Pair device", exact: true }).waitFor();
  await page.getByRole("button", { name: "Pair device", exact: true }).click();
  const pairingInput = page.getByLabel("Pairing code", { exact: true });
  const rejectedPairingPayload = "iroh-hub-pairing-secret-payload";
  await pairingInput.fill(rejectedPairingPayload);
  await page.evaluate(() =>
    window.__HUB_TEST__.failNext(
      "approve_pairing",
      "invalid_pairing_code",
    ),
  );
  await page.getByRole("button", { name: "Pair", exact: true }).click();
  await page.getByRole("alert").filter({ hasText: "invalid_pairing_code" }).waitFor();
  assert.equal(
    await pairingInput.inputValue(),
    "",
    "pairing payload remained after settlement",
  );
  await assertSecretAbsent(page, rejectedPairingPayload, "pairing payload");
  await page.screenshot({
    path: path.join(artifacts, "devices-pairing-approval-error.png"),
  });
  await page.getByRole("button", { name: "Close", exact: true }).click();

  // The mocked remote device is "f" x 64 at key version 2; its ledger row carries that target.
  const remote = page.locator(
    `.device-ledger-list button[data-focus-target="device:${"f".repeat(64)}:2"]`,
  );
  await remote.focus();
  await page.keyboard.press("Enter");
  await page.getByRole("button", { name: "Revoke device", exact: true }).click();
  // The device panel asks through the shared confirmation, an alert dialog named by its question.
  const revokeDialog = page.getByRole("alertdialog", {
    name: "Revoke Device fffffff?",
    exact: true,
  });
  await revokeDialog.waitFor();
  await assertFocused(
    page,
    revokeDialog.getByRole("button", { name: "Cancel", exact: true }),
    "revoke safe initial action",
  );
  const modalText = await revokeDialog.innerText();
  assert.ok(
    modalText.includes("signed out of your account"),
    "revoke confirmation omitted its consequence",
  );
  const fetchesBeforeRevoke = await page.evaluate(
    () => window.__HUB_TEST__.snapshotFetches(),
  );
  await page.evaluate(() =>
    window.__HUB_TEST__.setNextRevokeOutcome({
      snapshotNull: true,
      networkRefreshFailed: true,
    }),
  );
  await revokeDialog.getByRole("button", { name: "Revoke device", exact: true }).click();
  await page.getByText("Device revoked", { exact: true }).waitFor();
  await page
    .getByText("The device was revoked, but some views may take a moment to update.")
    .first()
    .waitFor();
  assert.equal(
    await page.evaluate(() => window.__HUB_TEST__.snapshotFetches()),
    fetchesBeforeRevoke + 1,
    "snapshot:null did not trigger a fresh canonical snapshot",
  );
  assert.deepEqual(
    (await page.evaluate(() => window.__HUB_TEST__.governanceCalls())).at(-1),
    {
      command: "revoke_device",
      deviceId: "f".repeat(64),
      deviceGeneration: 2,
    },
    "revoke command changed exact device tuple",
  );
  await page.screenshot({
    path: path.join(
      artifacts,
      "devices-revoke-committed-degraded.png",
    ),
  });

  const local = page
    .locator(".device-ledger-list button")
    .filter({ hasText: "This device" });
  await local.click();
  assert.equal(
    await page.getByRole("button", { name: "Revoke device", exact: true }).count(),
    0,
    "local device exposed revoke action",
  );
  await context.close();
}

async function captureActivityRevisionEvidence({ browser, url, artifacts }) {
  const state = mockState();
  const unsafePlaintext = "activity-private-plaintext";
  const unsafeCiphertext = "activity-private-ciphertext";
  state.activity = Array.from({ length: 60 }, (_, index) => ({
    deliveryId: `delivery-${index}`,
    packetId: `packet-${index}`,
    localDeviceId: "d".repeat(64),
    localDeviceGeneration: 1,
    direction: index % 2 === 0 ? "outgoing" : "incoming",
    peerAccountId: "b".repeat(64),
    deliveryRevision: index + 1,
    packetKind: "generic",
    contentType: "text/plain; charset=utf-8",
    byteCount: index + 1,
    createdAtMs: Date.now() - index * 1_000,
    state: index % 2 === 0 ? "received" : "sent",
    localDelivery: null,
    payload: unsafePlaintext,
    ciphertext: unsafeCiphertext,
  }));
  state.providerActivity = [
    {
      sequence: 1,
      occurredAtMs: Date.now(),
      direction: "inbound",
      outcome: "accepted",
      byteCount: 24,
      contentIdPrefix: "content",
      ciphertextHashPrefix: "ciphertext-hash",
      endpointIdPrefix: "endpoint",
      authorizedPeerAccountId: "b".repeat(64),
      payload: unsafePlaintext,
      ciphertext: unsafeCiphertext,
    },
  ];

  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  const intervalsBeforeOpen = (
    await page.evaluate(() => window.__HUB_TEST__.resources())
  ).intervals;
  await page
    .locator('.product-topbar [data-focus-origin="activity-trigger"]')
    .click();
  await page.getByRole("heading", { name: "Network activity" }).waitFor();
  const activityFrame = page.locator("#activity-sidebar");
  assert.equal(
    await activityFrame.getAttribute("role"),
    "complementary",
    "Activity frame lost complementary semantics",
  );
  assert.equal(
    await activityFrame.getAttribute("aria-labelledby"),
    "activity-sidebar-title",
    "Activity frame lost its title association",
  );
  assert.deepEqual(
    await activityFrame.evaluate((element) => ({
      kind: element.dataset.utilityFrameKind,
      presentation: element.dataset.utilityPresentation,
      compactPresentation: element.dataset.utilityCompactPresentation,
      edge: element.dataset.utilityEdge,
      size: element.dataset.utilitySize,
      position: getComputedStyle(element).position,
      right: Math.round(Number.parseFloat(getComputedStyle(element).right)),
      width: Math.round(element.getBoundingClientRect().width),
    })),
    {
      kind: "network-activity",
      presentation: "rail",
      compactPresentation: "sheet",
      edge: "right",
      size: "standard",
      position: "fixed",
      right: 16,
      width: 372,
    },
    "Activity did not use shared desktop frame geometry",
  );
  assert.deepEqual(
    await activityFrame.locator(".activity-scroll").evaluate((element) => ({
      owner: element.dataset.utilityScrollOwner,
      overflowY: getComputedStyle(element).overflowY,
    })),
    { owner: "true", overflowY: "auto" },
    "Activity query body stopped owning its scroll",
  );
  assert.equal(
    await page.locator(".activity-sidebar").evaluate(
      (sidebar) => getComputedStyle(sidebar).opacity,
    ),
    "1",
    "Activity overlay faded its backing surface",
  );

  const chronologyRows = page.locator(
    ".activity-scroll > .activity-list > li",
  );
  await chronologyRows.first().waitFor();
  assert.equal(
    await chronologyRows.count(),
    50,
    "recent Activity chronology was not capped at 50",
  );
  const sanitized = await page.evaluate(async () => {
    const { activityStore } = await import(
      "/src/features/activity/activityStore.ts"
    );
    return JSON.stringify(activityStore.getState().recent);
  });
  assert.equal(sanitized.includes(unsafePlaintext), false);
  assert.equal(sanitized.includes(unsafeCiphertext), false);
  assert.equal((await page.locator("body").innerText()).includes(unsafePlaintext), false);
  assert.equal((await page.locator("body").innerText()).includes(unsafeCiphertext), false);
  await page.screenshot({
    path: path.join(artifacts, "activity-sidebar-50.png"),
  });

  const callsAfterOpen = await page.evaluate(
    () => window.__HUB_TEST__.recentActivityCalls(),
  );
  await page.waitForTimeout(3_200);
  assert.equal(
    await page.evaluate(() => window.__HUB_TEST__.recentActivityCalls()),
    callsAfterOpen,
    "visible Activity used timer polling",
  );
  assert.equal(
    (await page.evaluate(() => window.__HUB_TEST__.resources())).intervals,
    intervalsBeforeOpen,
    "visible Activity added an interval",
  );

  await page.evaluate(() => {
    window.__HUB_TEST__.failNext("get_recent_activity", "store_unavailable");
    window.__HUB_TEST__.setActivity([], [], 8);
    window.__HUB_TEST__.emitStateChanged(8);
  });
  const refreshError = page.locator(".activity-sidebar-error");
  await refreshError.waitFor();
  assert.equal(
    await chronologyRows.count(),
    50,
    "failed refresh discarded safe Activity rows",
  );
  await page.screenshot({
    path: path.join(artifacts, "activity-refresh-degraded.png"),
  });

  const callsBeforeRetry = await page.evaluate(
    () => window.__HUB_TEST__.recentActivityCalls(),
  );
  await refreshError.getByRole("button", { name: "Retry", exact: true }).click();
  await refreshError.waitFor({ state: "detached" });
  assert.equal(
    await page.evaluate(() => window.__HUB_TEST__.recentActivityCalls()),
    callsBeforeRetry + 1,
    "explicit Activity retry did not issue exactly one query",
  );

  const activityHost = page.locator(
    '.utility-inspector-host[data-utility-kind="network-activity"]',
  );
  const desktopSession = await activityHost.getAttribute(
    "data-utility-session",
  );
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(
    await activityHost.getAttribute("data-utility-session"),
    desktopSession,
    "compact Activity sheet replaced its Utility Store session",
  );
  const compactFrame = await activityFrame.evaluate((element) => {
    const bounds = element.getBoundingClientRect();
    return {
      edge: element.dataset.utilityEdge,
      presentation: element.dataset.utilityPresentation,
      compactPresentation: element.dataset.utilityCompactPresentation,
      rightInset: window.innerWidth - bounds.right,
      leftInset: bounds.left,
      width: bounds.width,
    };
  });
  assert.equal(compactFrame.edge, "right");
  assert.equal(compactFrame.presentation, "rail");
  assert.equal(compactFrame.compactPresentation, "sheet");
  assert.ok(
    Math.abs(compactFrame.rightInset - 16.88) < 1,
    `compact Activity right safe-area inset drifted: ${compactFrame.rightInset}`,
  );
  assert.ok(
    Math.abs(compactFrame.leftInset - 16.88) < 1,
    `compact Activity left safe-area inset drifted: ${compactFrame.leftInset}`,
  );
  assert.ok(
    Math.abs(compactFrame.width - 356.25) < 1,
    `compact Activity sheet width drifted: ${compactFrame.width}`,
  );
  await page.setViewportSize({ width: 1280, height: 800 });

  await page.getByRole("button", { name: "Close activity" }).click();
  const callsAfterClose = await page.evaluate(
    () => window.__HUB_TEST__.recentActivityCalls(),
  );
  await page.evaluate(() => {
    window.__HUB_TEST__.setActivity([], [], 9);
    window.__HUB_TEST__.emitStateChanged(9);
  });
  await page.waitForFunction(async () => {
    const { canonicalStore } = await import(
      "/src/state/canonical/canonicalStore.ts"
    );
    return canonicalStore.getState().revision >= 9;
  });
  assert.equal(
    await page.evaluate(() => window.__HUB_TEST__.recentActivityCalls()),
    callsAfterClose,
    "closed Activity queried after revision invalidation",
  );

  const trace = {
    recentLimit: 50,
    callsAfterOpen,
    callsBeforeRetry,
    callsAfterRetry: callsBeforeRetry + 1,
    callsAfterClose,
    activityIntervalDelta: 0,
    closedRevisionQueryDelta: 0,
    safeRowsPreservedOnFailure: 50,
    payloadOrCiphertextRetained: false,
  };
  await writeFile(
    path.join(artifacts, "activity-revision-query-trace.json"),
    `${JSON.stringify(trace, null, 2)}\n`,
  );
  await context.close();
}

async function captureActivityRouteEvidence({ browser, url, artifacts }) {
  const state = mockState();
  const nextCursor = {
    createdAtMs: 1_700_000_000_000,
    deliveryId: "page-one-tail",
  };
  const firstPage = [
    activityFixture("route-pending", {
      state: "pending",
      direction: "outgoing",
      packetKind: "generic",
      createdAtMs: 1_700_000_003_000,
    }),
    activityFixture("route-friend", {
      state: "received",
      direction: "incoming",
      packetKind: "friend_request",
      createdAtMs: 1_700_000_002_000,
    }),
    activityFixture("route-failed", {
      state: "failed",
      direction: "outgoing",
      packetKind: "friend_decision",
      createdAtMs: 1_700_000_001_000,
    }),
  ];
  const secondPage = [
    activityFixture("page-two", {
      state: "sent",
      direction: "outgoing",
      packetKind: "generic",
      createdAtMs: 1_699_999_999_000,
    }),
  ];
  state.activity = firstPage;
  state.activityPages = [
    {
      after: null,
      response: {
        revision: state.snapshot.revision,
        items: firstPage,
        nextCursor,
      },
    },
    {
      after: nextCursor,
      response: {
        revision: state.snapshot.revision,
        items: secondPage,
        nextCursor: null,
      },
    },
  ];

  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installVisibilityTestControl);
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  const visibilityListenersBeforeActivity = (
    await page.evaluate(() => window.__HUB_TEST__.resources())
  ).documentVisibilitychange;
  await page
    .locator('.product-topbar [data-focus-origin="activity-trigger"]')
    .click();
  await page
    .getByRole("button", {
      name: "Network activity, 2 items need attention",
      exact: true,
    })
    .waitFor();
  assert.equal(
    await page.locator(".activity-attention-badge").innerText(),
    "2",
    "Activity badge omitted actionable loaded records",
  );
  assert.equal(
    await page
      .locator(".activity-attention-badge")
      .evaluate((element) => getComputedStyle(element).animationIterationCount),
    "1",
    "Activity badge repeats autonomously",
  );
  await page.getByRole("button", { name: "Show all activity" }).click();
  await page.getByRole("heading", { name: "All network activity", exact: true }).waitFor();
  assert.deepEqual(await productRouterState(page), {
    pathname: "/activity",
    accountId: "a".repeat(64),
  });
  await page.locator(".activity-route .activity-item").first().waitFor();
  assert.equal(
    await page.locator(".activity-route .activity-item").count(),
    3,
    "Activity route did not preserve first backend page",
  );
  assert.equal(
    await page.locator(".activity-route .provider-activity").count(),
    0,
    "Activity route fabricated unavailable provider history",
  );
  assert.equal(await page.locator(".activity-route .provider-activity").count(), 0);
  assert.equal(
    await page.locator(".traffic-current-trace").count(),
    3,
    "TrafficCurrent did not sample the visible bounded stream",
  );
  assert.equal(
    (await page.evaluate(() => window.__HUB_TEST__.resources()))
      .documentVisibilitychange,
    visibilityListenersBeforeActivity,
    "Activity route leaked a visibility listener",
  );
  await page.evaluate(() => window.__setHubVisualHidden(true));
  await page.locator('.traffic-current[data-motion-paused="hidden"]').waitFor();
  assert.equal(
    await page
      .locator(".traffic-current-trace")
      .first()
      .evaluate(
        (element) =>
          getComputedStyle(element, "::after").animationPlayState,
      ),
    "paused",
    "TrafficCurrent did not pause while document was hidden",
  );
  await page.evaluate(() => window.__setHubVisualHidden(false));
  await page.screenshot({
    path: path.join(artifacts, "activity-route.png"),
  });

  const callsBeforeFilter = await page.evaluate(
    () => window.__HUB_TEST__.activityPageCalls(),
  );
  await page.getByText("Activity filters", { exact: true }).click();
  await page.getByLabel("Direction").selectOption("incoming");
  assert.equal(await page.locator(".activity-route .activity-item").count(), 1);
  assert.equal(
    await page.evaluate(() => window.__HUB_TEST__.activityPageCalls()),
    callsBeforeFilter,
    "loaded-data filter issued another backend query",
  );
  await page.getByRole("button", { name: "Clear filters" }).click();
  await page.locator(".activity-route .activity-item").first().waitFor();

  const firstSummary = page.locator(".activity-route .activity-item summary").first();
  await firstSummary.focus();
  await page.keyboard.press("Enter");
  assert.equal(await firstSummary.evaluate((element) => element.parentElement?.open), true);
  await page.screenshot({
    path: path.join(artifacts, "activity-detail.png"),
  });

  await page
    .locator(".activity-route .activity-item")
    .first()
    .getByRole("button", { name: "Retry", exact: true })
    .click();
  await page
    .getByText("Retry requested. Delivery remains pending.", { exact: true })
    .waitFor();

  await page.evaluate(() =>
    window.__HUB_TEST__.setNextDeliveryActionOutcome({
      state: "cancelled",
      mailboxDelete: "failed",
    }),
  );
  const firstActivityItem = page
    .locator(".activity-route .activity-item")
    .first();
  await firstActivityItem
    .getByRole("button", { name: "Cancel delivery", exact: true })
    .click();
  await firstActivityItem
    .getByRole("group", { name: "Cancel this delivery?", exact: true })
    .getByRole("button", { name: "Cancel delivery", exact: true })
    .click();
  await page
    .getByText(
      "Local retries cancelled. The mailbox copy could not be deleted; the peer may still receive it.",
      { exact: true },
    )
    .waitFor();
  assert.deepEqual(
    (await page.evaluate(() => window.__HUB_TEST__.deliveryActionCalls())).slice(-2),
    [
      {
        command: "retry_delivery",
        peerAccountId: "b".repeat(64),
        deliveryId: "route-pending",
      },
      {
        command: "cancel_delivery",
        peerAccountId: "b".repeat(64),
        deliveryId: "route-pending",
      },
    ],
    "delivery controls changed target identity",
  );
  await page.screenshot({
    path: path.join(artifacts, "activity-mailbox-delete-failed.png"),
  });

  const productView = page.locator(".product-view");
  const scrollBefore = await productView.evaluate((element) => element.scrollTop);
  const nextButton = page.getByRole("button", { name: "Next", exact: true });
  await nextButton.focus();
  await page.keyboard.press("Enter");
  await page.waitForFunction(async () => {
    const { activityStore } = await import(
      "/src/features/activity/activityStore.ts"
    );
    return activityStore.getState().page.items?.[0]?.deliveryId === "page-two";
  });
  assert.deepEqual(
    (await page.evaluate(() => window.__HUB_TEST__.activityPageCursors())).at(-1),
    nextCursor,
    "Activity route changed backend cursor",
  );
  assert.equal(
    await productView.evaluate((element) => element.scrollTop),
    scrollBefore,
    "Activity pagination stole route scroll",
  );
  assert.equal(
    await page
      .getByRole("button", { name: "Previous", exact: true })
      .evaluate((element) => document.activeElement === element),
    true,
    "Activity pagination did not hand focus to the available control",
  );
  await page.getByRole("button", { name: "Previous", exact: true }).click();
  await page.waitForFunction(async () => {
    const { activityStore } = await import(
      "/src/features/activity/activityStore.ts"
    );
    return (
      activityStore.getState().page.items?.[0]?.deliveryId === "route-pending"
    );
  });
  assert.equal(
    (await page.evaluate(() => window.__HUB_TEST__.activityPageCursors())).at(-1),
    null,
    "Activity previous page did not restore the exact prior cursor",
  );

  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({
    path: path.join(artifacts, "activity-route-compact.png"),
    fullPage: true,
  });
  await page.emulateMedia({ forcedColors: "active", reducedMotion: "reduce" });
  assert.equal(
    await page
      .locator(".traffic-current-trace")
      .first()
      .evaluate(
        (element) =>
          getComputedStyle(element, "::after").animationName,
      ),
    "none",
    "TrafficCurrent kept moving under reduced motion",
  );
  assert.equal(
    await page.locator(".activity-route canvas").count(),
    0,
    "TrafficCurrent activated an unapproved canvas/GPU path",
  );
  await page.screenshot({
    path: path.join(
      artifacts,
      "activity-route-forced-colors-reduced-motion.png",
    ),
    fullPage: true,
  });
  await writeFile(
    path.join(artifacts, "activity-current-trace.json"),
    `${JSON.stringify(
      {
        renderingPath: "dom-css",
        gpuGateActivated: false,
        visibleTraceCount: 3,
        maximumTraceCount: 6,
        actionableBadgeCount: 2,
        badgeAnimationIterations: 1,
        reducedMotionAnimationName: "none",
        pausesWhenHidden: true,
        visibilityListenerDisposed: true,
        canvasCount: 0,
      },
      null,
      2,
    )}\n`,
  );
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  assert.equal(
    (await page.evaluate(() => window.__HUB_TEST__.resources()))
      .documentVisibilitychange,
    visibilityListenersBeforeActivity - 1,
    "TrafficCurrent visibility listener survived route unmount",
  );
  await context.close();
}

function installVisibilityTestControl() {
  let hidden = false;
  Object.defineProperty(document, "hidden", {
    configurable: true,
    get: () => hidden,
  });
  window.__setHubVisualHidden = (next) => {
    hidden = next;
    document.dispatchEvent(new Event("visibilitychange"));
  };
}

function activityFixture(deliveryId, overrides = {}) {
  return {
    deliveryId,
    packetId: `packet-${deliveryId}`,
    localDeviceId: "d".repeat(64),
    localDeviceGeneration: 1,
    direction: "outgoing",
    peerAccountId: "b".repeat(64),
    deliveryRevision: 1,
    packetKind: "generic",
    contentType: "text/plain; charset=utf-8",
    byteCount: 42,
    createdAtMs: 1_700_000_000_000,
    state: "pending",
    localDelivery: {
      attemptCount: 1,
      lastAttemptAtMs: 1_700_000_000_000,
      nextRetryAtMs: null,
      terminalAtMs: null,
    },
    ...overrides,
  };
}

async function captureSettingsEvidence({ browser, url, artifacts }) {
  const state = mockState();
  const accountA = state.snapshot.account.accountId;
  const preferenceKey = "hub.appearance.v1";
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
    reducedMotion: "no-preference",
  });
  await context.addInitScript(
    ({ key }) => localStorage.setItem(key, "{corrupt"),
    { key: preferenceKey },
  );
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.getByRole("link", { name: "Settings", exact: true }).click();
  await page.getByRole("heading", { name: "Settings", exact: true }).waitFor();
  assert.equal(await page.getByRole("link", { name: "Language & region" }).count(), 0);
  const wideNavigator = page.locator(".settings-navigator-wide");
  assert.deepEqual(
    await wideNavigator
      .locator(".settings-navigator-group > h2")
      .allTextContents(),
    ["Account", "Experience", "System"],
    "Settings navigator lost its command groups",
  );
  assert.equal(
    await wideNavigator.getByRole("searchbox").count(),
    0,
    "Settings kept search for a six-item navigator",
  );
  assert.equal(
    await wideNavigator.getByRole("link", { name: "General" }).count(),
    0,
    "Settings exposed the informational General route",
  );
  assert.equal(
    await wideNavigator.getByRole("link", { name: "Desktop" }).count(),
    0,
    "Settings exposed unavailable desktop controls",
  );
  await wideNavigator
    .getByRole("link", { name: "Profile", exact: true })
    .focus();
  await page.keyboard.press("ArrowDown");
  await assertFocused(
    page,
    wideNavigator.getByRole("link", {
      name: "Identity & privacy",
      exact: true,
    }),
    "Settings ArrowDown target",
  );
  await page.keyboard.press("End");
  await assertFocused(
    page,
    wideNavigator.getByRole("link", {
      name: "About & diagnostics",
      exact: true,
    }),
    "Settings End target",
  );
  await navigateProductRouter(page, "/settings/language", {
    state: { accountId: accountA },
  });
  await page
    .getByRole("heading", { name: "Language & region", exact: true })
    .waitFor();
  assert.equal(
    await page
      .getByRole("radio", { name: "System default (English)", exact: true })
      .isChecked(),
    true,
    "direct language route did not default to the System option",
  );
  assert.equal(
    await page.getByRole("radio", { name: "English", exact: true }).isChecked(),
    false,
    "direct language route pre-checked the explicit English option",
  );
  assert.equal(
    await page.getByRole("radio", { name: "Türkçe", exact: true }).count(),
    1,
    "direct language route did not offer the Türkçe option",
  );
  await navigateProductRouter(page, "/settings/appearance", {
    state: { accountId: accountA },
  });
  const repaired = await page.evaluate((key) => JSON.parse(localStorage.getItem(key)), preferenceKey);
  assert.equal(repaired.version, 1);
  await page.screenshot({
    path: path.join(artifacts, "settings-desktop.png"),
  });

  await page.getByRole("link", { name: "Appearance & motion", exact: true }).click();
  await page.waitForFunction(async () => {
    const { productRouter } = await import("/src/app/router/router.tsx");
    return productRouter.state.location.pathname === "/settings/appearance";
  });
  await page.getByRole("combobox", { name: /^Theme/ }).selectOption("light");
  assert.equal(
    await page.locator(".settings-preview-dock-item").count(),
    1,
    "appearance preview omitted the Dock edge",
  );
  assert.equal(
    await page.locator(".settings-preview-bubble").count(),
    1,
    "appearance preview omitted the message surface",
  );
  assert.equal(
    await page.locator(".settings-preview-panel [data-preview-focus]").count(),
    1,
    "appearance preview omitted the focused control",
  );
  await page
    .getByRole("combobox", { name: /^Ambient effects/ })
    .selectOption("off");
  await page
    .getByRole("combobox", { name: /^Ambient effects/ })
    .selectOption("low");
  await page
    .getByRole("combobox", { name: /^App background/ })
    .selectOption("mist");
  assert.equal(
    await page.evaluate(() => document.documentElement.dataset.hubBackground),
    "mist",
    "background preset did not preview through typed root state",
  );
  assert.equal(
    await page.evaluate(() => document.documentElement.dataset.hubTheme),
    "light",
  );
  assert.equal(
    await page.evaluate((key) => JSON.parse(localStorage.getItem(key)).theme, preferenceKey),
    "system",
    "appearance preview persisted before explicit commit",
  );
  await page.screenshot({
    path: path.join(artifacts, "settings-preview.png"),
  });
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  assert.equal(
    await page.evaluate(() => document.documentElement.dataset.hubTheme),
    "system",
    "route exit did not roll back appearance preview",
  );
  assert.equal(
    await page.evaluate(() => document.documentElement.dataset.hubBackground),
    "none",
    "route exit did not roll back background preview",
  );

  await page.getByRole("link", { name: "Settings", exact: true }).click();
  await page.getByRole("link", { name: "Appearance & motion", exact: true }).click();
  await page.getByRole("heading", { name: "Appearance & motion", exact: true }).waitFor();
  await page.getByRole("combobox", { name: /^Theme/ }).selectOption("dark");
  await page.getByRole("button", { name: "Keep changes", exact: true }).click();
  await page.waitForFunction(
    (key) => JSON.parse(localStorage.getItem(key)).theme === "dark",
    preferenceKey,
  );

  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.getByRole("combobox", { name: /^Motion/ }).selectOption("full");
  assert.equal(
    await page.evaluate(() =>
      getComputedStyle(document.documentElement)
        .getPropertyValue("--hub-motion-route")
        .trim(),
    ),
    "0ms",
    "full motion preference overrode reduced-motion system bound",
  );
  await page
    .getByRole("combobox", { name: /^Material/ })
    .selectOption("reduced-transparency");
  assert.equal(
    await page.evaluate(
      () => String(document.documentElement.dataset.hubMaterial === "solid"),
    ),
    "true",
  );
  await page
    .getByRole("button", { name: "Network activity", exact: true })
    .click();
  const activitySurface = page.locator("#activity-sidebar");
  await activitySurface.waitFor();
  assert.equal(
    await activitySurface.evaluate((element) => getComputedStyle(element).backdropFilter),
    "none",
    "reduced-transparency preference retained inspector blur",
  );
  await page.getByRole("button", { name: "Close activity" }).click();
  await page.getByRole("button", { name: "Cancel preview", exact: true }).click();
  await page.emulateMedia({ reducedMotion: "no-preference" });

  await page.getByRole("link", { name: "Profile", exact: true }).click();
  const profileForm = page.locator(".settings-profile-form");
  const displayName = profileForm.getByLabel("Display name", { exact: true });
  await displayName.fill("<invalid>");
  await page.evaluate(() =>
    window.__HUB_TEST__.failNext("update_profile", "invalid_display_name"),
  );
  await profileForm.getByRole("button", { name: "Save", exact: true }).click();
  await page
    .getByText("Profile details are invalid.", { exact: true })
    .waitFor();
  assert.equal(
    await displayName.getAttribute("aria-invalid"),
    "true",
    "profile backend validation was not associated with Display name",
  );
  const displayNameDescription = await displayName.getAttribute(
    "aria-describedby",
  );
  assert.ok(displayNameDescription, "profile validation description missing");
  assert.match(
    await profileForm
      .locator(`[id="${displayNameDescription}"]`)
      .innerText(),
    /Enter a display name/u,
    "profile field did not expose its bounded validation message",
  );
  await page.screenshot({
    path: path.join(artifacts, "settings-profile-error.png"),
  });

  await displayName.fill("Updated identity");
  const fetchesBeforePending = await page.evaluate(
    () => window.__HUB_TEST__.snapshotFetches(),
  );
  await page.evaluate(() =>
    window.__HUB_TEST__.failNext("update_profile", "profile_refresh_pending"),
  );
  await profileForm.getByRole("button", { name: "Save", exact: true }).click();
  await page
    .getByText(
      "Profile update may have committed. Current account state was refreshed.",
      { exact: true },
    )
    .waitFor();
  assert.equal(
    await page.evaluate(() => window.__HUB_TEST__.snapshotFetches()),
    fetchesBeforePending + 1,
    "profile_refresh_pending did not fetch canonical state",
  );
  await page.screenshot({
    path: path.join(artifacts, "settings-profile-degraded.png"),
  });

  await profileForm.getByRole("button", { name: "Save", exact: true }).click();
  await page.getByText("Profile saved locally.", { exact: false }).waitFor();
  await page.waitForFunction(async () => {
    const { canonicalStore } = await import(
      "/src/state/canonical/canonicalStore.ts"
    );
    const loadState = canonicalStore.getState().loadState;
    return (
      loadState.kind === "ready" &&
      loadState.snapshot.account.state === "ready" &&
      loadState.snapshot.account.profile?.displayName === "Updated identity"
    );
  });

  await page.setViewportSize({ width: 390, height: 844 });
  const compactNavigator = page.locator(".settings-navigator-compact");
  const compactNavigatorTrigger = compactNavigator.locator("summary");
  await compactNavigatorTrigger.click();
  const compactNavigatorOverlay = compactNavigator.locator(
    ".settings-navigator-overlay",
  );
  await compactNavigatorOverlay.waitFor();
  await compactNavigatorOverlay.getByRole("link").first().focus();
  await page.keyboard.press("Escape");
  assert.equal(
    await compactNavigator.getAttribute("open"),
    null,
    "compact Settings navigator ignored Escape",
  );
  await assertFocused(
    page,
    compactNavigatorTrigger,
    "compact Settings navigator trigger",
  );
  await compactNavigatorTrigger.click();
  await page.mouse.click(1, 1);
  assert.equal(
    await compactNavigator.getAttribute("open"),
    null,
    "compact Settings navigator ignored outside pointer dismissal",
  );
  const compactWidths = await page.evaluate(() => ({
    scrollWidth: document.documentElement.scrollWidth,
    clientWidth: document.documentElement.clientWidth,
  }));
  assert.ok(
    compactWidths.scrollWidth <= compactWidths.clientWidth + 1,
    `compact Settings overflowed horizontally: ${JSON.stringify(compactWidths)}`,
  );
  await page.screenshot({
    path: path.join(artifacts, "settings-compact.png"),
    fullPage: true,
  });
  await page.setViewportSize({ width: 1280, height: 800 });

  const accountB = "z".repeat(64);
  await page.evaluate(
    ({ accountId }) => {
      window.__HUB_TEST__.setAccount(accountId, 30);
      window.__HUB_TEST__.emitStateChanged(30);
    },
    { accountId: accountB },
  );
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.waitForFunction(async () => {
    const { appearanceStore } = await import("/src/state/appearance/appearanceStore.ts");
    return appearanceStore.getState().committed !== null;
  });
  assert.deepEqual(
    await page.evaluate(() => {
      const root = document.documentElement;
      return {
        theme: root.dataset.hubTheme,
        preview: String(root.dataset.hubMaterial === "solid"),
      };
    }),
    { theme: "system", preview: "false" },
    "preferences crossed the account boundary",
  );
  assert.equal(
    await page.evaluate((key) => JSON.parse(localStorage.getItem(key)).theme, preferenceKey),
    "dark",
    "account switch rewrote prior account preferences",
  );
  await writeFile(
    path.join(artifacts, "settings-preferences-trace.json"),
    `${JSON.stringify(
      {
        corruptionRepaired: true,
        previewPersistedBeforeCommit: false,
        routeExitRolledBack: true,
        systemReducedMotionUpperBound: true,
        reducedTransparencyApplied: true,
        profileRefreshTriggered: true,
        accountBoundaryPreserved: true,
      },
      null,
      2,
    )}\n`,
  );
  await context.close();
}

async function captureContentContributionEvidence({ browser, url, artifacts }) {
  const state = mockState();
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, state);
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.getByRole("link", { name: "Settings", exact: true }).click();
  await page.getByRole("link", { name: "Content contribution", exact: true }).click();
  const section = page.locator(".content-contribution-section");
  await section
    .getByRole("heading", { name: "Content contribution", exact: true })
    .waitFor();
  assert.ok(
    (await page.evaluate(() => window.__HUB_TEST__.contentSettingsCalls())) >= 1,
    "content policy edit opened without reading current policy",
  );
  assert.ok(
    (await section.innerText()).includes(
      "These controls do not reveal plaintext and do not select, send, download, or pin files.",
    ),
    "content policy omitted ciphertext/file-management boundary",
  );
  await page.screenshot({
    path: path.join(artifacts, "content-contribution-allowed.png"),
  });
  await section.locator(".settings-usage").scrollIntoViewIfNeeded();
  await page.screenshot({
    path: path.join(artifacts, "content-contribution-usage.png"),
  });

  const enabled = section.locator('.settings-toggle input[type="checkbox"]').first();
  const paused = section.locator('.settings-toggle input[type="checkbox"]').nth(1);
  await paused.check();
  await section.getByLabel("Disk limit").fill("2");
  await section.getByLabel("Content limit").fill("250");
  await section.getByLabel("Concurrent transfers").fill("6");
  await section.getByLabel("Upload rate").fill("4");
  await section.getByLabel("Retention").fill("14");
  await section.getByLabel("Network").selectOption("require_allowed");
  await section.getByLabel("Battery").selectOption("allow_constrained");
  await section.getByRole("button", { name: "Save", exact: true }).click();
  const savedNotice = section.getByText("Contribution policy saved.", { exact: true });
  await savedNotice.waitFor();
  assert.deepEqual(
    (await page.evaluate(() => window.__HUB_TEST__.contentPolicyCalls())).at(-1),
    {
      expectedRevision: 1,
      enabled: true,
      paused: true,
      maxDiskBytes: 2_147_483_648,
      maxContentCount: 250,
      maxServeConcurrency: 6,
      maxUploadBytesPerSecond: 4_194_304,
      networkCondition: "require_allowed",
      batteryCondition: "allow_constrained",
      retentionMs: 1_209_600_000,
    },
    "content policy submission omitted or changed a complete policy field",
  );
  await savedNotice.scrollIntoViewIfNeeded();
  await page.screenshot({
    path: path.join(artifacts, "content-contribution-paused.png"),
  });

  const freshSettings = {
    ...state.settings,
    revision: 12,
    policyRevision: 9,
    enabled: false,
    paused: false,
    maxContentCount: 333,
    decision: "disabled",
  };
  const readsBeforeRefreshPending = await page.evaluate(
    () => window.__HUB_TEST__.contentSettingsCalls(),
  );
  await page.evaluate((nextSettings) => {
    window.__HUB_TEST__.setContentSettings(nextSettings);
    window.__HUB_TEST__.failNext(
      "update_content_resource_settings",
      "content_resource_policy_refresh_pending",
    );
  }, freshSettings);
  await section.getByRole("button", { name: "Save", exact: true }).click();
  const refreshPendingNotice = section
    .getByText(
      "Policy may have committed. Current policy was fetched again before editing continues.",
      { exact: true },
    );
  await refreshPendingNotice.waitFor();
  assert.equal(await enabled.isChecked(), false);
  assert.equal(await section.getByLabel("Content limit").inputValue(), "333");
  assert.equal(
    await page.evaluate(() => window.__HUB_TEST__.contentSettingsCalls()),
    readsBeforeRefreshPending + 1,
    "refresh-pending policy did not refetch exactly once",
  );
  await refreshPendingNotice.scrollIntoViewIfNeeded();
  await page.screenshot({
    path: path.join(artifacts, "content-contribution-refresh-pending.png"),
  });

  await page.evaluate(() =>
    window.__HUB_TEST__.failNext(
      "update_content_resource_settings",
      "content_resource_policy_failed",
    ),
  );
  await section.getByRole("button", { name: "Save", exact: true }).click();
  const conflictNotice = section.getByText(
    "Resource policy could not be saved.",
    { exact: true },
  );
  await conflictNotice.waitFor();
  await conflictNotice.scrollIntoViewIfNeeded();
  await page.screenshot({
    path: path.join(artifacts, "content-contribution-conflict.png"),
  });

  await page.getByRole("link", { name: "About & diagnostics", exact: true }).click();
  const diagnostics = page.locator(".settings-diagnostics");
  await diagnostics.waitFor();
  const diagnosticsText = await diagnostics.innerText();
  assert.equal(/healthy|release ready|all systems/i.test(diagnosticsText), false);
  await page.screenshot({
    path: path.join(artifacts, "settings-diagnostics.png"),
  });
  await context.close();
}

async function assertSecretAbsent(page, secret, label) {
  const surfaces = await page.evaluate(() => [
    document.body?.innerText ?? "",
    ...Array.from(
      document.querySelectorAll("input, textarea"),
      (element) => element.value,
    ),
    ...Array.from(
      { length: localStorage.length },
      (_, index) => localStorage.getItem(localStorage.key(index)) ?? "",
    ),
    ...Array.from(
      { length: sessionStorage.length },
      (_, index) => sessionStorage.getItem(sessionStorage.key(index)) ?? "",
    ),
  ]);
  assert.equal(
    surfaces.some((surface) => surface.includes(secret)),
    false,
    `${label} remained in DOM or web storage`,
  );
}

async function captureRelationshipActionEvidence({ browser, url, artifacts }) {
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, mockState());
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();

  await page.evaluate(() => {
    window.__HUB_TEST__.failNext("block_contact", "friend_decision_failed");
  });
  await choosePeopleAction(page, "Ada", "Block");
  const blockDialog = page.getByRole("dialog", { name: "Block person" });
  await blockDialog.getByRole("button", { name: "Block", exact: true }).click();
  const exactError = blockDialog.getByText(
    "Action failed (friend_decision_failed).",
    { exact: true },
  );
  await exactError.waitFor();
  assert.match(await exactError.innerText(), /friend_decision_failed/);
  await blockDialog.getByRole("button", { name: "Close", exact: true }).click();

  await page.getByRole("tab", { name: /^Pending / }).click();
  await choosePeopleAction(page, "Mert", "Ignore");
  await page.getByRole("tab", { name: /^Ignored / }).click();
  await page
    .locator('[data-contact-state="ignored"]')
    .getByText("Mert", { exact: true })
    .waitFor({ state: "attached" });

  await page.evaluate(() => {
    window.__HUB_TEST__.setContacts(
      [
        {
          accountId: "b".repeat(64),
          state: "accepted",
          requestId: null,
          canAccept: false,
          canIgnore: false,
          canBlock: true,
          profile: {
            displayName: "Ada",
            about: "Distributed systems",
            status: "Ready",
            hasAvatar: false,
            revision: 3,
          },
        },
        {
          accountId: "7".repeat(64),
          state: "pending",
          requestId: "request-2",
          canAccept: true,
          canIgnore: true,
          canBlock: true,
          profile: {
            displayName: "Nora",
            about: "Pending private about",
            status: "Pending private status",
            hasAvatar: false,
            revision: 1,
          },
        },
      ],
      9,
    );
    window.__HUB_TEST__.emitStateChanged(9);
  });
  await page.getByRole("tab", { name: /^Pending / }).click();
  await page.getByRole("button", { name: "Accept Nora" }).waitFor();
  await page.getByRole("button", { name: "Accept Nora" }).click();
  await page.getByRole("tab", { name: /^Accepted / }).click();
  await page
    .locator('[data-contact-state="accepted"]')
    .getByText("Nora", { exact: true })
    .waitFor();

  await choosePeopleAction(page, "Ada", "Block");
  await blockDialog.getByRole("button", { name: "Block", exact: true }).click();
  await blockDialog.waitFor({ state: "hidden" });
  await page.waitForFunction(
    () => document.activeElement?.id === "people-heading",
  );
  await page.getByRole("tab", { name: /^Blocked / }).click();
  await page
    .locator('[data-contact-state="blocked"]')
    .getByText("Ada", { exact: true })
    .waitFor({ state: "attached" });
  await page.waitForFunction((blockedAccountId) => {
    const key = `hub.ui-layout.v1.${encodeURIComponent("a".repeat(64))}`;
    const serialized = localStorage.getItem(key);
    return serialized !== null && !serialized.includes(blockedAccountId);
  }, "b".repeat(64));
  assert.deepEqual(
    await page.evaluate(() => window.__HUB_TEST__.relationshipCalls()),
    ["ignore_contact", "accept_contact", "block_contact"],
  );
  await page.screenshot({
    path: path.join(artifacts, "people-relationship-actions.png"),
  });
  await context.close();
}

async function choosePeopleAction(page, displayName, action) {
  const label = `More actions for ${displayName}`;
  await page.getByRole("button", { name: label, exact: true }).click();
  await page.getByRole("menu", { name: label }).getByRole("menuitem", {
    name: action,
    exact: true,
  }).click();
}

async function captureFriendFlowEvidence({ browser, url, artifacts }) {
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, mockState());
  const page = await context.newPage();
  const consoleMessages = [];
  page.on("console", (message) => consoleMessages.push(message.text()));
  await page.goto(url);
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();

  await page
    .getByRole("button", { name: "Copy friend invite", exact: true })
    .click();
  assert.equal(
    await page.evaluate(() => window.__HUB_TEST__.clipboardText()),
    "hub1-friend-code-demo",
    "friend invite copy did not use the explicit published invite",
  );
  await page
    .getByRole("button", { name: "Show friend invite QR", exact: true })
    .click();
  await page
    .getByRole("dialog", { name: "Friend invite QR", exact: true })
    .waitFor();
  await page
    .getByRole("dialog", { name: "Friend invite QR", exact: true })
    .getByRole("button", { name: "Close", exact: true })
    .click();

  await page.evaluate(() => {
    window.__HUB_TEST__.setFriendInvite(null, 8);
    window.__HUB_TEST__.emitStateChanged(8);
  });
  const publishButton = page.getByRole("button", {
    name: "Retry friend invite",
    exact: true,
  });
  await publishButton.waitFor();
  await publishButton.click();
  await page.waitForFunction(
    () =>
      document.querySelector(".friend-code strong")?.textContent ===
      "hub1-published-friend-code",
  );
  await assertSecretAbsentFromStorageAndLogs(
    page,
    consoleMessages,
    "hub1-published-friend-code",
  );

  const outcomes = [
    {
      secret: "target-direct-secret",
      expected: "direct_verified",
      screenshot: "friend-outcome-direct.png",
      response: {
        deliveryPath: "direct_receipt",
        receiptVerified: true,
        outboxPending: false,
        localFriendInvitePrepared: true,
        deliveryStateDegraded: false,
        networkRefreshFailed: false,
      },
    },
    {
      secret: "target-mailbox-secret",
      expected: "mailbox_submitted",
      screenshot: "friend-outcome-mailbox.png",
      response: {
        deliveryPath: "mailbox_submitted",
        receiptVerified: false,
        outboxPending: true,
        localFriendInvitePrepared: true,
        deliveryStateDegraded: false,
        networkRefreshFailed: false,
      },
    },
    {
      secret: "target-deferred-secret",
      expected: "deferred",
      screenshot: "friend-outcome-deferred.png",
      response: {
        deliveryPath: "deferred",
        receiptVerified: false,
        outboxPending: true,
        localFriendInvitePrepared: true,
        deliveryStateDegraded: false,
        networkRefreshFailed: false,
      },
    },
    {
      secret: "target-degraded-secret",
      expected: "degraded",
      screenshot: "friend-outcome-degraded.png",
      response: {
        deliveryPath: "mailbox_submitted",
        receiptVerified: false,
        outboxPending: true,
        localFriendInvitePrepared: false,
        deliveryStateDegraded: true,
        networkRefreshFailed: true,
      },
    },
  ];
  for (const [index, outcome] of outcomes.entries()) {
    if (outcome.expected === "deferred") {
      await page.evaluate(() => {
        window.__HUB_TEST__.setNetworkState("stopped", 20);
        window.__HUB_TEST__.emitStateChanged(20);
      });
    }
    const callsBefore = await page.evaluate(
      () => window.__HUB_TEST__.friendRequestCalls(),
    );
    await page.evaluate(
      (response) => window.__HUB_TEST__.setNextFriendOutcome(response),
      outcome.response,
    );
    await page
      .getByRole("button", { name: "Add person", exact: true })
      .click();
    const codeInput = page
      .getByRole("dialog", { name: "Add person", exact: true })
      .getByRole("textbox", { name: "Friend invite", exact: true });
    await codeInput.fill(outcome.secret);
    assert.equal(
      await page.evaluate(() => window.__HUB_TEST__.friendRequestCalls()),
      callsBefore,
      "recognizing a friend invite auto-submitted it",
    );
    await page
      .getByRole("button", { name: "Send request", exact: true })
      .click();
    await page
      .locator(`[data-outcome="${outcome.expected}"]`)
      .waitFor();
    await assertSecretAbsentFromPageStorageAndLogs(
      page,
      consoleMessages,
      outcome.secret,
    );
    await page.screenshot({
      path: path.join(artifacts, outcome.screenshot),
    });
    assert.equal(
      await page.evaluate(() => window.__HUB_TEST__.friendRequestCalls()),
      callsBefore + 1,
      `friend outcome ${index} did not use one explicit submit`,
    );
  }

  const staleSecret = "stale-target-secret";
  const currentSecret = "current-target-secret";
  const staleCallsBefore = await page.evaluate(
    () => window.__HUB_TEST__.friendRequestCalls(),
  );
  await page.evaluate(() => {
    window.__HUB_TEST__.setNextFriendOutcome({
      deliveryPath: "deferred",
      receiptVerified: false,
      outboxPending: true,
      localFriendInvitePrepared: true,
      deliveryStateDegraded: false,
      networkRefreshFailed: false,
    });
    window.__HUB_TEST__.holdNextFriendRequest();
  });
  await page.getByRole("button", { name: "Add person", exact: true }).click();
  const staleDialog = page.getByRole("dialog", {
    name: "Add person",
    exact: true,
  });
  const staleInput = staleDialog.getByRole("textbox", {
    name: "Friend invite",
    exact: true,
  });
  await staleInput.fill(staleSecret);
  const staleSubmit = staleDialog.getByRole("button", {
    name: "Send request",
    exact: true,
  });
  await staleSubmit.evaluate((button) => {
    button.click();
    button.click();
  });
  assert.equal(await staleInput.inputValue(), "", "submitted input was retained");
  const lockedSession = await page.evaluate(async () => {
    const { utilityStore } = await import(
      "/src/state/utility/utilityStore.ts"
    );
    const modal = utilityStore.getState().modal;
    if (modal.status !== "open") throw new Error("held modal missing");
    const duplicate = utilityStore.getState().openModal({
      kind: "friend-code-qr",
      target: { accountId: "a".repeat(64) },
      origin: "friend-code-qr-trigger",
    });
    return {
      sessionId: modal.sessionId,
      dismissBlocked: modal.dismissBlocked,
      duplicate,
    };
  });
  assert.equal(lockedSession.dismissBlocked, true, "held request did not lock");
  assert.equal(lockedSession.duplicate, false, "held request allowed second modal");
  await page.keyboard.press("Escape");
  await page.locator(".dialog-backdrop").dispatchEvent("mousedown");
  await staleDialog
    .getByRole("button", { name: "Close", exact: true })
    .click({ force: true });
  assert.equal(await staleDialog.count(), 1, "busy request allowed user dismissal");
  assert.equal(
    await page.evaluate(() => window.__HUB_TEST__.friendRequestCalls()),
    staleCallsBefore + 1,
    "duplicate busy submit started a second request",
  );
  const privilegedClose = await page.evaluate(async (sessionId) => {
    const { utilityStore } = await import(
      "/src/state/utility/utilityStore.ts"
    );
    return utilityStore
      .getState()
      .closeModal(sessionId, "invalid-target-or-system");
  }, lockedSession.sessionId);
  assert.deepEqual(privilegedClose, {
    status: "closed",
    reason: "invalid-target-or-system",
  });
  await staleDialog.waitFor({ state: "detached" });

  await page.getByRole("button", { name: "Add person", exact: true }).click();
  const replacementDialog = page.getByRole("dialog", {
    name: "Add person",
    exact: true,
  });
  await replacementDialog.waitFor();
  await page.evaluate(() => window.__HUB_TEST__.releaseNextFriendRequest());
  await page.waitForTimeout(50);
  assert.equal(
    await replacementDialog.count(),
    1,
    "stale request completion closed replacement modal",
  );
  assert.equal(
    await page.evaluate(async () => {
      const { utilityStore } = await import(
        "/src/state/utility/utilityStore.ts"
      );
      const modal = utilityStore.getState().modal;
      return modal.status === "open" && modal.dismissBlocked;
    }),
    false,
    "stale request completion locked replacement modal",
  );
  await replacementDialog
    .getByRole("button", { name: "Close", exact: true })
    .click();

  await page.evaluate(() => {
    window.__HUB_TEST__.setNextFriendOutcome({
      deliveryPath: "direct_receipt",
      receiptVerified: true,
      outboxPending: false,
      localFriendInvitePrepared: true,
      deliveryStateDegraded: false,
      networkRefreshFailed: false,
    });
  });
  await page.getByRole("button", { name: "Add person", exact: true }).click();
  const currentDialog = page.getByRole("dialog", {
    name: "Add person",
    exact: true,
  });
  await currentDialog
    .getByRole("textbox", { name: "Friend invite", exact: true })
    .fill(currentSecret);
  await currentDialog
    .getByRole("button", { name: "Send request", exact: true })
    .click();
  await page.locator('[data-outcome="direct_verified"]').waitFor();
  await page.locator('[data-outcome="direct_verified"]').waitFor();
  assert.equal(
    await page.locator('[data-outcome="deferred"]').count(),
    0,
    "stale request response replaced the current target outcome",
  );
  await assertSecretAbsentFromPageStorageAndLogs(
    page,
    consoleMessages,
    staleSecret,
  );
  await assertSecretAbsentFromPageStorageAndLogs(
    page,
    consoleMessages,
    currentSecret,
  );
  await writeFile(
    path.join(artifacts, "friend-flow-secret-safety.json"),
    `${JSON.stringify(
      {
        explicitPublish: true,
        copy: true,
        qr: true,
        autoSubmit: false,
        storageSecretAbsent: true,
        logSecretAbsent: true,
        staleResponseRejected: true,
      },
      null,
      2,
    )}\n`,
  );
  await context.close();
}

async function assertSecretAbsentFromPageStorageAndLogs(
  page,
  consoleMessages,
  secret,
) {
  const exposed = await page.evaluate((candidate) => {
    const storage = [
      ...Object.entries(localStorage),
      ...Object.entries(sessionStorage),
    ];
    return {
      body: document.body.innerText.includes(candidate),
      storage: JSON.stringify(storage).includes(candidate),
    };
  }, secret);
  assert.equal(exposed.body, false, "friend target code remained in the DOM");
  assert.equal(
    exposed.storage,
    false,
    "friend target code was written to browser storage",
  );
  assert.equal(
    consoleMessages.some((message) => message.includes(secret)),
    false,
    "friend target code was written to console output",
  );
}

async function assertSecretAbsentFromStorageAndLogs(
  page,
  consoleMessages,
  secret,
) {
  const stored = await page.evaluate((candidate) => {
    const storage = [
      ...Object.entries(localStorage),
      ...Object.entries(sessionStorage),
    ];
    return JSON.stringify(storage).includes(candidate);
  }, secret);
  assert.equal(stored, false, "friend invite was written to browser storage");
  assert.equal(
    consoleMessages.some((message) => message.includes(secret)),
    false,
    "friend invite was written to console output",
  );
}

async function waitForLayoutAccount(page, accountId) {
  await page.waitForFunction(
    async (expectedAccountId) => {
      const { uiLayoutStore } = await import(
        "/src/state/layout/uiLayoutStore.ts"
      );
      const state = uiLayoutStore.getState();
      return (
        state.accountId === expectedAccountId &&
        state.hydration === "ready" &&
        state.document?.accountId === expectedAccountId
      );
    },
    accountId,
  );
}

async function currentLayoutDocument(page) {
  return page.evaluate(async () => {
    const { uiLayoutStore } = await import(
      "/src/state/layout/uiLayoutStore.ts"
    );
    return structuredClone(uiLayoutStore.getState().document);
  });
}

async function failNextLayoutWrite(page, diagnostic) {
  await page.evaluate((failureDiagnostic) => {
    const original = Storage.prototype.setItem;
    Storage.prototype.setItem = function failOneLayoutWrite(key, value) {
      Storage.prototype.setItem = original;
      if (String(key).startsWith("hub.ui-layout.v1.")) {
        throw new Error(failureDiagnostic);
      }
      return original.call(this, key, value);
    };
  }, diagnostic);
}

async function openActiveCanvasAction(page, action) {
  const layout = await currentLayoutDocument(page);
  const canvasId = layout.messages.lastDestination.canvasId;
  const canvas = layout.messages.canvases[canvasId];
  assert.ok(canvas, `active Canvas missing before ${action}`);
  const trigger = page.getByRole("button", { name: `Actions for ${canvas.name}`, exact: true });
  await trigger.click();
  await page.getByRole("menuitem", { name: action, exact: true }).click();
  return trigger;
}

async function exerciseMessagesCanvasLifecycle(browser) {
  const accountId = "a".repeat(64);
  const canvasState = mockState();
  const acceptedContact = canvasState.snapshot.account.contacts.find(
    (contact) => contact.state === "accepted",
  );
  canvasState.snapshot.account.contacts.push({
    ...structuredClone(acceptedContact),
    accountId: "d".repeat(64),
    profile: {
      ...structuredClone(acceptedContact.profile),
      displayName: "Lin",
    },
  });
  canvasState.snapshot.account.contacts.push({
    ...structuredClone(acceptedContact),
    accountId: "e".repeat(64),
    profile: {
      ...structuredClone(acceptedContact.profile),
      displayName: "Mira",
    },
  });
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
    reducedMotion: "reduce",
  });
  await context.addInitScript(installTauriMock, canvasState);
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.getByRole("link", { name: "Messages", exact: true }).click();
  await page
    .getByRole("heading", { name: "Choose an accepted person", exact: true })
    .waitFor();
  assert.equal(
    (await currentLayoutDocument(page)).messages.canvasOrder.length,
    0,
    "bare Messages route created a Canvas implicitly",
  );
  await page.screenshot({
    path: path.join(artifacts, "messages-canvas-zero.png"),
  });

  const routeBeforeFailedCreate = (await productRouterState(page)).pathname;
  await failNextLayoutWrite(page, "test_canvas_create_write_failed");
  await page.getByRole("button", { name: "Create Canvas", exact: true }).click();
  await page.getByPlaceholder("Name this Canvas").fill("Uncommitted Canvas");
  await page.getByRole("button", { name: "Create", exact: true }).click();
  await page
    .getByRole("alert")
    .getByText("Canvas could not be created on this device.", { exact: true })
    .waitFor();
  assert.equal(
    (await productRouterState(page)).pathname,
    routeBeforeFailedCreate,
    "failed Canvas creation navigated to an uncommitted route",
  );
  assert.equal(
    (await currentLayoutDocument(page)).messages.canvasOrder.length,
    0,
    "failed Canvas creation changed committed layout",
  );
  assert.equal(
    await page.getByPlaceholder("Name this Canvas").inputValue(),
    "Uncommitted Canvas",
    "failed Canvas creation discarded the editable name",
  );
  await page.evaluate(async () => {
    const { productRouter } = await import("/src/app/router/router.tsx");
    globalThis.__canvasOriginalNavigate = productRouter.navigate;
    productRouter.navigate = (to) => {
      if (typeof to === "string" && to.startsWith("/messages/canvases/")) return Promise.reject(new Error("test_canvas_navigation_failed"));
      return globalThis.__canvasOriginalNavigate(to);
    };
  });
  await page.getByRole("button", { name: "Retry", exact: true }).click();
  await page.getByRole("dialog", { name: "Create Canvas", exact: true }).waitFor({ state: "detached" });
  assert.equal((await currentLayoutDocument(page)).messages.canvasOrder.length, 1, "retried Canvas creation did not commit exactly once");
  assert.equal((await productRouterState(page)).pathname, routeBeforeFailedCreate, "navigation rejection changed the durable create fallback route");
  await page.evaluate(async () => { const { productRouter } = await import("/src/app/router/router.tsx"); productRouter.navigate = globalThis.__canvasOriginalNavigate; delete globalThis.__canvasOriginalNavigate; });
  await page
    .getByRole("heading", { name: "Choose an accepted person", exact: true })
    .waitFor();

  for (const name of [
    "Planning",
    "Operations",
    "Support",
    "Research",
    "Personal",
    "Archive",
  ]) {
    await page.getByRole("button", { name: "Create Canvas", exact: true }).click();
    await page.getByPlaceholder("Name this Canvas").fill(name);
    await page.getByRole("button", { name: "Create", exact: true }).click();
    await page.getByRole("heading", { name, exact: true }).waitFor();
    if (name === "Planning") {
      await page.getByRole("button", { name: "Add panel", exact: true }).focus();
      await page.keyboard.press("Enter");
      await page
        .locator(".canvas-empty-picker select")
        .selectOption({ label: "Ada" });
      await page
        .getByRole("button", { name: "Add panel", exact: true })
        .click();
      await page.getByRole("button", { name: "Focus Ada panel" }).waitFor();
      assert.equal(
        await page.locator(".canvas-toolbar").count(),
        0,
        "Canvas retained its permanent full-width control band",
      );
      assert.equal(
        await page
          .getByLabel("Manage Canvas panels", { exact: true })
          .count(),
        1,
        "Canvas panel tools were not consolidated into the view rail",
      );
      await page
        .getByLabel("Manage Canvas panels", { exact: true })
        .click();
      await page.getByRole("combobox").selectOption({
        label: "Lin",
      });
      await page.getByRole("button", { name: "Split right", exact: true }).focus();
      await page.keyboard.press("Enter");
      await page.getByRole("button", { name: "Focus Lin panel" }).waitFor();
      await page.waitForFunction(
        () =>
          document.querySelectorAll(
            "[data-canvas-panel-container-id] .conversation-panel",
           ).length === 2,
      );
      const canvasPanelGeometry = await page
        .locator("[data-canvas-panel-container-id]")
        .evaluateAll((panels) =>
          panels.map((panel) => {
            const composer = panel.querySelector(".message-composer");
            const timeline = panel.querySelector(".message-timeline");
            const send = panel.querySelector(".message-composer button");
            const header = panel.querySelector(":scope > header");
            const conversation = panel.querySelector(
              ":scope > .conversation-panel",
            );
            if (
              !(composer instanceof HTMLElement) ||
              !(timeline instanceof HTMLElement) ||
              !(send instanceof HTMLElement) ||
              !(header instanceof HTMLElement) ||
              !(conversation instanceof HTMLElement)
            ) {
              return { valid: false };
            }
            const panelRect = panel.getBoundingClientRect();
            const composerRect = composer.getBoundingClientRect();
            const sendRect = send.getBoundingClientRect();
            const headerRect = header.getBoundingClientRect();
            const conversationRect = conversation.getBoundingClientRect();
            return {
              valid:
                composerRect.height > 0 &&
                timeline.clientHeight > 0 &&
                composerRect.top >= panelRect.top &&
                composerRect.bottom <= panelRect.bottom + 1 &&
                sendRect.bottom <= panelRect.bottom + 1 &&
                panelRect.bottom <= window.innerHeight + 1 &&
                Math.abs(headerRect.bottom - conversationRect.top) <= 1 &&
                getComputedStyle(conversation).borderTopWidth === "0px" &&
                getComputedStyle(header).borderLeftWidth === "0px",
              panelBottom: panelRect.bottom,
              composerBottom: composerRect.bottom,
              sendBottom: sendRect.bottom,
              viewportBottom: window.innerHeight,
            };
          }),
        );
      assert.equal(
        canvasPanelGeometry.every((panel) => panel.valid),
        true,
        `Canvas panel clipped its timeline or composer: ${JSON.stringify(canvasPanelGeometry)}`,
      );
      await page.screenshot({
        path: path.join(artifacts, "messages-canvas-multi-panel.png"),
      });
      const adaPanelFocus = page.getByRole("button", {
        name: "Focus Ada panel",
        exact: true,
      });
      await adaPanelFocus.focus();
      await page.keyboard.press("Shift+F10");
      await page
        .getByRole("menuitem", { name: "Focus Ada panel", exact: true })
        .waitFor();
      await page.keyboard.press("Escape");
      await assertFocused(
        page,
        adaPanelFocus,
        "Canvas panel context-menu origin",
      );
      const beforeContextFocus = await currentLayoutDocument(page);
      const adaPanelId = await adaPanelFocus.evaluate(
        (element) =>
          element.closest("[data-canvas-panel-container-id]")?.dataset
            .canvasPanelContainerId,
      );
      assert.ok(adaPanelId, "Ada Canvas panel id missing");
      await adaPanelFocus.click({ button: "right" });
      await page
        .getByRole("menuitem", { name: "Focus Ada panel", exact: true })
        .click();
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        beforeContextFocus.layoutRevision + 1,
      );
      assert.equal(
        (await currentLayoutDocument(page)).messages.canvases[
          beforeContextFocus.messages.lastDestination.canvasId
        ].focusedPanelId,
        adaPanelId,
        "panel context menu targeted a different Canvas panel",
      );
      const resizeBaseline = await currentLayoutDocument(page);
      const planningCanvasId =
        resizeBaseline.messages.lastDestination.canvasId;
      const resizeRendersBefore = await page
        .locator("[data-canvas-panel-container-id] .conversation-panel")
        .evaluateAll((elements) =>
          elements.map((element) => element.dataset.renderCount),
        );
      await resizeCanvasBoundaryByPointer(page, 72, "preview");
      assert.equal(
        await page.locator(".canvas-viewport").getAttribute("data-resizing"),
        "true",
        "pointer resize did not expose active Canvas state",
      );
      assert.equal(
        await page
          .locator('.canvas-resize-handle[data-resizing="true"]')
          .count(),
        1,
        "pointer resize did not expose the exact active separator",
      );
      assert.deepEqual(
        await currentLayoutDocument(page),
        resizeBaseline,
        "resize preview wrote persistent layout before release",
      );
      assert.deepEqual(
        await page
          .locator("[data-canvas-panel-container-id] .conversation-panel")
          .evaluateAll((elements) =>
            elements.map((element) => element.dataset.renderCount),
          ),
        resizeRendersBefore,
        "resize pointer frames rerendered conversation content",
      );
      await page.screenshot({
        path: path.join(artifacts, "messages-canvas-resize-preview.png"),
      });
      await page.keyboard.press("Escape");
      await page.mouse.up();
      assert.deepEqual(
        await currentLayoutDocument(page),
        resizeBaseline,
        "Escape did not restore exact committed resize weights",
      );

      await resizeCanvasBoundaryByPointer(page, 72, "commit");
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        resizeBaseline.layoutRevision + 1,
      );
      const pointerResize = await currentLayoutDocument(page);
      assert.equal(
        pointerResize.layoutRevision,
        resizeBaseline.layoutRevision + 1,
        "pointer resize did not create exactly one layout write",
      );
      assert.notDeepEqual(
        pointerResize.messages.canvases[planningCanvasId].root,
        resizeBaseline.messages.canvases[planningCanvasId].root,
        "pointer resize did not commit new normalized weights",
      );

      const resizeHandle = page
        .getByRole("separator", {
          name: "Resize adjacent Canvas panels",
          exact: true,
        })
        .first();
      const resizeRange = {
        minimum: Number(await resizeHandle.getAttribute("aria-valuemin")),
        maximum: Number(await resizeHandle.getAttribute("aria-valuemax")),
        current: Number(await resizeHandle.getAttribute("aria-valuenow")),
        text: await resizeHandle.getAttribute("aria-valuetext"),
      };
      assert.ok(
        resizeRange.minimum <= resizeRange.current &&
          resizeRange.current <= resizeRange.maximum,
        `resize separator exposed an incoherent range: ${JSON.stringify(resizeRange)}`,
      );
      assert.match(
        resizeRange.text ?? "",
        /%/u,
        "resize separator omitted localized percentage text",
      );
      await resizeHandle.focus();
      await page.keyboard.press("Home");
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        pointerResize.layoutRevision + 1,
      );
      assert.equal(
        Number(await resizeHandle.getAttribute("aria-valuenow")),
        Number(await resizeHandle.getAttribute("aria-valuemin")),
        "Home did not move the Canvas separator to its exact minimum",
      );
      await resizeHandle.focus();
      await page.keyboard.press("End");
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        pointerResize.layoutRevision + 2,
      );
      const keyboardResize = await currentLayoutDocument(page);
      assert.equal(
        Number(await resizeHandle.getAttribute("aria-valuenow")),
        Number(await resizeHandle.getAttribute("aria-valuemax")),
        "End did not move the Canvas separator to its exact maximum",
      );
      assert.equal(
        keyboardResize.layoutRevision,
        pointerResize.layoutRevision + 2,
        "keyboard Home and End did not create exactly two semantic layout writes",
      );

      const beforeFailedResize = structuredClone(keyboardResize);
      await page.evaluate(() => {
        const original = Storage.prototype.setItem;
        Storage.prototype.setItem = function failOneLayoutWrite(key, value) {
          Storage.prototype.setItem = original;
          if (String(key).startsWith("hub.ui-layout.v1.")) {
            throw new Error("test_layout_write_failed");
          }
          return original.call(this, key, value);
        };
      });
      await resizeHandle.focus();
      await page.keyboard.press("ArrowRight");
      await page
        .getByRole("button", {
          name: "Retry saving local layout",
          exact: true,
        })
        .waitFor();
      await page
        .getByText(
          "Canvas layout could not be saved. The committed layout was restored.",
          { exact: true },
        )
        .waitFor();
      assert.deepEqual(
        await currentLayoutDocument(page),
        beforeFailedResize,
        "failed write replaced the last committed in-memory layout",
      );
      await page
        .getByRole("button", {
          name: "Retry saving local layout",
          exact: true,
        })
        .click();
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        beforeFailedResize.layoutRevision + 1,
      );
      const retriedResize = await currentLayoutDocument(page);

      const standardTree = structuredClone(
        retriedResize.messages.canvases[planningCanvasId].root,
      );
      await page.setViewportSize({ width: 760, height: 800 });
      await page.screenshot({
        path: path.join(artifacts, "messages-canvas-resize-compact.png"),
        fullPage: true,
      });
      assert.deepEqual(
        (await currentLayoutDocument(page)).messages.canvases[
          planningCanvasId
        ].root,
        standardTree,
        "compact presentation overwrote committed standard ratios",
      );
      await page.setViewportSize({ width: 1280, height: 800 });
      assert.deepEqual(
        (await currentLayoutDocument(page)).messages.canvases[
          planningCanvasId
        ].root,
        standardTree,
        "standard ratios were not restored after compact presentation",
      );

      const beforeRestart = await currentLayoutDocument(page);
      await page.reload();
      await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
      await page.getByRole("link", { name: "Messages", exact: true }).click();
      await page
        .getByRole("heading", { name: "Planning", exact: true })
        .waitFor();
      assert.deepEqual(
        (await currentLayoutDocument(page)).messages,
        beforeRestart.messages,
        "restart did not restore Canvas order, destination, panels, focus, and geometry",
      );
      const appearanceBaseline = await currentLayoutDocument(page);
      await page
        .getByRole("button", {
          name: "Customize Ada panel",
          exact: true,
        })
        .click();
      const appearanceInspector = page.locator(
        ".messages-appearance-inspector",
      );
      await appearanceInspector.waitFor();
      const firstAppearanceSession = await page
        .locator(".utility-inspector-host")
        .getAttribute("data-utility-session");
      const panelRadius = appearanceInspector.getByLabel("Panel radius", {
        exact: true,
      });
      await panelRadius.evaluate((element) => {
        element.value = "4";
        element.dispatchEvent(new InputEvent("input", { bubbles: true }));
      });
      await page.waitForFunction(
        () =>
          document
            .querySelector(
              '[data-canvas-panel-container-id] [aria-label="Customize Ada panel"]',
            )
            ?.closest("[data-canvas-panel-container-id]")
            ?.style.getPropertyValue("--messages-panel-radius") === "4px",
      );
      assert.deepEqual(
        await currentLayoutDocument(page),
        appearanceBaseline,
        "appearance preview wrote persistence before completion",
      );
      await page.screenshot({
        path: path.join(artifacts, "messages-canvas-appearance-preview.png"),
      });
      await page.keyboard.press("Escape");
      await appearanceInspector.waitFor({ state: "detached" });
      assert.deepEqual(
        await currentLayoutDocument(page),
        appearanceBaseline,
        "Escape committed an appearance preview",
      );

      await page
        .getByRole("button", {
          name: "Customize Ada panel",
          exact: true,
        })
        .click();
      await failNextLayoutWrite(page, "test_unrelated_layout_write_failed");
      const unrelatedAppearanceFailure = await page.evaluate(async () => {
        const { uiLayoutStore } = await import(
          "/src/state/layout/uiLayoutStore.ts"
        );
        return uiLayoutStore
          .getState()
          .rememberClassicAccount("d".repeat(64));
      });
      assert.equal(unrelatedAppearanceFailure.status, "failed");
      assert.match(
        unrelatedAppearanceFailure.retryToken,
        /^ui-layout-retry-\d+$/u,
        "unrelated storage failure did not own its retry token",
      );
      await appearanceInspector
        .getByLabel("Material", { exact: true })
        .selectOption("soft-glass");
      await page
        .getByRole("button", {
          name: "Retry saving local layout",
          exact: true,
        })
        .waitFor();
      assert.deepEqual(
        await currentLayoutDocument(page),
        appearanceBaseline,
        "appearance blocked behind an unrelated failure changed layout",
      );
      assert.equal(
        await appearanceInspector
          .getByLabel("Material", { exact: true })
          .inputValue(),
        "soft-glass",
        "failed appearance commit discarded the editable preview",
      );
      assert.equal(
        await appearanceInspector
          .getByRole("button", { name: "Undo", exact: true })
          .isDisabled(),
        true,
        "blocked appearance commit created a false retry/undo owner",
      );
      await page
        .getByRole("button", {
          name: "Retry saving local layout",
          exact: true,
        })
        .click();
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        appearanceBaseline.layoutRevision + 1,
      );
      await appearanceInspector
        .getByLabel("Frame tint", { exact: true })
        .selectOption("accent");
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        appearanceBaseline.layoutRevision + 2,
      );
      const committedAppearance = await currentLayoutDocument(page);
      assert.equal(
        committedAppearance.layoutRevision,
        appearanceBaseline.layoutRevision + 2,
        "appearance stayed blocked after unrelated retry completed",
      );
      assert.equal(
        await appearanceInspector
          .getByLabel("Material", { exact: true })
          .inputValue(),
        "soft-glass",
        "retrying unrelated layout work discarded appearance draft",
      );
      await appearanceInspector
        .getByRole("button", {
          name: "Close Messages appearance",
          exact: true,
        })
        .click();
      await appearanceInspector.waitFor({ state: "detached" });
      await page
        .getByRole("button", {
          name: "Customize Lin panel",
          exact: true,
        })
        .click();
      assert.equal(
        await page.locator(".messages-appearance-inspector").count(),
        1,
        "appearance reopen spawned a second inspector",
      );
      const secondAppearanceSession = await page
        .locator(".utility-inspector-host")
        .getAttribute("data-utility-session");
      assert.notEqual(
        secondAppearanceSession,
        firstAppearanceSession,
        "appearance reopen reused a stale target session",
      );
      const stalePreviewAccepted = await page.evaluate(
        async ({ ownerSessionId, accountId, canvasId, panelId }) => {
          const { utilityStore } = await import(
            "/src/state/utility/utilityStore.ts"
          );
          return utilityStore.getState().previewAppearance({
            ownerSessionId: Number(ownerSessionId),
            generation: 99,
            target: {
              scope: "panel",
              accountId,
              canvasId,
              panelId,
            },
            appearance: {
              material: "solid",
              background: { kind: "none" },
              surfaceOpacity: 1,
              frameStrength: 0.35,
              frameTint: "neutral",
              panelRadius: 2,
              incomingBubbleSurface: "neutral",
              outgoingBubbleSurface: "accent",
              bubbleRadius: 16,
            },
          });
        },
        {
          ownerSessionId: firstAppearanceSession,
          accountId,
          canvasId: planningCanvasId,
          panelId: Object.entries(
            committedAppearance.messages.canvases[planningCanvasId].panels,
          ).find(([, panel]) => panel.source.accountId === "b".repeat(64))[0],
        },
      );
      assert.equal(
        stalePreviewAccepted,
        false,
        "stale appearance session changed the retargeted inspector",
      );
      const beforeLinOverride = await currentLayoutDocument(page);
      await appearanceInspector
        .getByLabel("Frame tint", { exact: true })
        .selectOption("accent");
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        beforeLinOverride.layoutRevision + 1,
      );
      const withLinOverride = await currentLayoutDocument(page);
      await appearanceInspector
        .getByRole("button", {
          name: "Reset to Canvas style",
          exact: true,
        })
        .click();
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        withLinOverride.layoutRevision + 1,
      );
      const resetAppearance = await currentLayoutDocument(page);
      const linPanelEntry = Object.entries(
        resetAppearance.messages.canvases[planningCanvasId].panels,
      ).find(([, panel]) => panel.source.accountId === "d".repeat(64));
      assert.deepEqual(
        linPanelEntry[1].appearanceOverrides,
        {},
        "panel reset copied values instead of revealing Canvas inheritance",
      );
      const beforeApplyCanvas = structuredClone(
        resetAppearance.messages.canvases[planningCanvasId].appearance,
      );
      await appearanceInspector
        .getByLabel("Outgoing bubble", { exact: true })
        .selectOption("soft");
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        resetAppearance.layoutRevision + 1,
      );
      const beforeCanvasPromotion = await currentLayoutDocument(page);
      await appearanceInspector
        .getByRole("button", { name: "Apply to Canvas", exact: true })
        .click();
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        beforeCanvasPromotion.layoutRevision + 1,
      );
      const promotedAppearance = await currentLayoutDocument(page);
      assert.equal(
        promotedAppearance.messages.canvases[planningCanvasId].appearance
          .outgoingBubbleSurface,
        "soft",
        "explicit Apply to Canvas did not promote validated appearance",
      );
      await failNextLayoutWrite(page, "test_appearance_undo_write_failed");
      await appearanceInspector
        .getByRole("button", { name: "Undo", exact: true })
        .click();
      await page
        .getByRole("button", {
          name: "Retry saving local layout",
          exact: true,
        })
        .waitFor();
      assert.deepEqual(
        await currentLayoutDocument(page),
        promotedAppearance,
        "failed appearance undo changed committed layout",
      );
      assert.equal(
        await appearanceInspector
          .getByRole("button", { name: "Undo", exact: true })
          .isDisabled(),
        false,
        "failed appearance undo discarded its retry intent",
      );
      await page
        .getByRole("button", {
          name: "Retry saving local layout",
          exact: true,
        })
        .click();
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        promotedAppearance.layoutRevision + 1,
      );
      const retriedUndo = await currentLayoutDocument(page);
      assert.deepEqual(
        retriedUndo.messages.canvases[planningCanvasId].appearance,
        beforeApplyCanvas,
        "retried appearance undo did not restore the prior Canvas layer",
      );
      await page.waitForFunction(() => {
        const inspector = document.querySelector(
          ".messages-appearance-inspector",
        );
        const undo = [...(inspector?.querySelectorAll("button") ?? [])].find(
          (button) => button.textContent?.trim() === "Undo",
        );
        return undo?.disabled === true;
      });
      const reconciledAppearance = await page.evaluate(async () => {
        const [{ uiLayoutStore }, { resolveAppearanceTarget }, { utilityStore }] =
          await Promise.all([
            import("/src/state/layout/uiLayoutStore.ts"),
            import(
              "/src/features/messages/appearance/appearanceTarget.ts"
            ),
            import("/src/state/utility/utilityStore.ts"),
          ]);
        const current = uiLayoutStore.getState().document;
        const inspector = utilityStore.getState().inspector;
        if (
          current === null ||
          inspector.status !== "open" ||
          inspector.descriptor.kind !== "messages-appearance"
        ) {
          return null;
        }
        return resolveAppearanceTarget(
          current,
          inspector.descriptor.target,
        )?.outgoingBubbleSurface;
      });
      assert.equal(
        await appearanceInspector
          .getByLabel("Outgoing bubble", { exact: true })
          .inputValue(),
        reconciledAppearance,
        "inspector draft did not reconcile to canonical appearance after retry",
      );
      assert.equal(
        await appearanceInspector
          .getByRole("button", { name: "Undo", exact: true })
          .isDisabled(),
        true,
        "retried appearance undo remained available after it committed",
      );
      await page.screenshot({
        path: path.join(artifacts, "messages-canvas-appearance-retarget.png"),
      });
      const beforeImageImport = await currentLayoutDocument(page);
      const tinyPng = createTinyPng();
      const backgroundInput = appearanceInspector.locator(
        'input[type="file"]',
      );
      await backgroundInput.setInputFiles({
        name: "local-background.png",
        mimeType: "image/png",
        buffer: tinyPng,
      });
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        beforeImageImport.layoutRevision + 1,
      );
      const importedImageLayout = await currentLayoutDocument(page);
      const importedLinPanel = Object.entries(
        importedImageLayout.messages.canvases[planningCanvasId].panels,
      ).find(([, panel]) => panel.source.accountId === "d".repeat(64));
      assert.equal(
        importedLinPanel[1].appearanceOverrides.background.kind,
        "managed-image",
        "deliberate image selection did not attach a managed asset id",
      );
      const importedAssetId =
        importedLinPanel[1].appearanceOverrides.background.assetId;
      assert.match(importedAssetId, /^asset-[a-f0-9]{48}$/u);
      const serializedManagedLayout = JSON.stringify(importedImageLayout);
      assert.doesNotMatch(
        serializedManagedLayout,
        /blob:|file:|data:image|local-background|image\/png|image\/webp|\\\\/u,
        "layout persisted image bytes, path, media type, or object URL",
      );
      await page
        .locator(".messages-managed-background")
        .first()
        .waitFor();
      const storedAssets = await page.evaluate(async (accountId) => {
        const { indexedDbManagedBackgroundStorage } = await import(
          "/src/features/messages/appearance/managedBackgroundAssets.ts"
        );
        return (await indexedDbManagedBackgroundStorage.list(accountId)).map(
          (asset) => ({
            assetId: asset.assetId,
            mediaType: asset.mediaType,
            width: asset.width,
            height: asset.height,
            mainBytes: asset.main.size,
            thumbnailBytes: asset.thumbnail.size,
          }),
        );
      }, accountId);
      assert.equal(storedAssets.length, 1);
      assert.equal(storedAssets[0].mediaType, "image/webp");
      assert.ok(storedAssets[0].mainBytes > 0);
      assert.ok(storedAssets[0].thumbnailBytes > 0);

      await backgroundInput.setInputFiles({
        name: "duplicate.png",
        mimeType: "image/png",
        buffer: tinyPng,
      });
      await page.waitForTimeout(100);
      assert.equal(
        (
          await page.evaluate(async (accountId) => {
            const { indexedDbManagedBackgroundStorage } = await import(
              "/src/features/messages/appearance/managedBackgroundAssets.ts"
            );
            return indexedDbManagedBackgroundStorage.list(accountId);
          }, accountId)
        ).length,
        1,
        "duplicate managed image created a second stored asset",
      );
      assert.equal(
        (await currentLayoutDocument(page)).layoutRevision,
        importedImageLayout.layoutRevision,
        "duplicate managed image created a redundant layout write",
      );

      await page.evaluate(() => {
        const original = window.createImageBitmap;
        window.createImageBitmap = (...args) => {
          window.createImageBitmap = original;
          return new Promise((resolve, reject) => {
            window.setTimeout(() => {
              original(...args).then(resolve, reject);
            }, 120);
          });
        };
      });
      await backgroundInput.setInputFiles({
        name: "stale.png",
        mimeType: "image/png",
        buffer: tinyPng,
      });
      await page
        .getByRole("button", {
          name: "Customize Ada panel",
          exact: true,
        })
        .click();
      await page.waitForTimeout(200);
      assert.deepEqual(
        await currentLayoutDocument(page),
        importedImageLayout,
        "stale import attached after appearance retarget",
      );
      await appearanceInspector
        .getByRole("button", {
          name: "Close Messages appearance",
          exact: true,
        })
        .click();
      await appearanceInspector.waitFor({ state: "detached" });
      await page
        .getByRole("button", {
          name: "Customize Lin panel",
          exact: true,
        })
        .click();
      await page.evaluate(() => {
        window.__HUB_TEST__.managedUrlRevokes = 0;
        const original = URL.revokeObjectURL;
        URL.revokeObjectURL = (url) => {
          window.__HUB_TEST__.managedUrlRevokes += 1;
          original.call(URL, url);
        };
      });
      const beforeRemoveImage = await currentLayoutDocument(page);
      await appearanceInspector
        .getByLabel("Background", { exact: true })
        .selectOption("none");
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        beforeRemoveImage.layoutRevision + 1,
      );
      await page.waitForFunction(
        () => window.__HUB_TEST__.managedUrlRevokes > 0,
      );
      const removedImage = await currentLayoutDocument(page);
      await appearanceInspector
        .getByRole("button", { name: "Undo", exact: true })
        .click();
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        removedImage.layoutRevision + 1,
      );
      await page.locator(".messages-managed-background").first().waitFor();
      await appearanceInspector
        .getByRole("button", {
          name: "Close Messages appearance",
          exact: true,
        })
        .click();
      await assertFocused(
        page,
        page.getByRole("button", {
          name: "Customize Lin panel",
          exact: true,
        }),
        "retargeted appearance trigger",
      );
      await page.reload();
      await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
      await page.getByRole("link", { name: "Messages", exact: true }).click();
      await page
        .getByRole("heading", { name: "Planning", exact: true })
        .waitFor();
      await page.locator(".messages-managed-background").first().waitFor();
      await page.screenshot({
        path: path.join(artifacts, "messages-canvas-managed-background.png"),
      });
      await page.evaluate(
        async ({ accountId, assetId }) => {
          const { indexedDbManagedBackgroundStorage } = await import(
            "/src/features/messages/appearance/managedBackgroundAssets.ts"
          );
          await indexedDbManagedBackgroundStorage.delete(accountId, assetId);
        },
        { accountId, assetId: importedAssetId },
      );
      await page.reload();
      await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
      await page.getByRole("link", { name: "Messages", exact: true }).click();
      await page
        .getByRole("button", {
          name: "Remove unavailable background",
          exact: true,
        })
        .waitFor();
      await page.screenshot({
        path: path.join(
          artifacts,
          "messages-canvas-managed-background-missing.png",
        ),
      });
      const missingBackgroundLayout = await currentLayoutDocument(page);
      await page
        .getByRole("button", {
          name: "Remove unavailable background",
          exact: true,
        })
        .click();
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        missingBackgroundLayout.layoutRevision + 1,
      );
      await writeFile(
        path.join(artifacts, "canvas-managed-assets-trace.json"),
        `${JSON.stringify(
          {
            sourceType: "image/png",
            storedType: "image/webp",
            sourcePathPersisted: false,
            sourceBytesPersistedInLayout: false,
            opaqueAssetId: importedAssetId,
            derivative: storedAssets[0],
            thumbnailCreated: true,
            duplicateAssetCount: 1,
            staleRetargetRejected: true,
            objectUrlRevoked: true,
            restartResolved: true,
            missingFallbackRemoved: true,
            orientation: "createImageBitmap-from-image",
            nativeCapabilityAdded: false,
          },
          null,
          2,
        )}\n`,
      );
      assert.deepEqual(
        (await currentLayoutDocument(page)).messages.canvases[
          planningCanvasId
        ].root,
        resetAppearance.messages.canvases[planningCanvasId].root,
        "inspector presentation width mutated Canvas geometry",
      );
      const dragBaseline = await currentLayoutDocument(page);
      await page.evaluate(() => {
        window.__HUB_TEST__.canvasPanelNodes = [
          ...document.querySelectorAll(
            "[data-canvas-panel-container-id] .conversation-panel",
          ),
        ];
      });
      const rendersBeforeDrag = await page
        .locator("[data-canvas-panel-container-id] .conversation-panel")
        .evaluateAll((elements) =>
          elements.map((element) => element.dataset.renderCount),
        );
      const cancelPreview = await dragCanvasPanel(
        page,
        "Ada",
        "Lin",
        "left",
        "preview",
      );
      assert.notEqual(
        cancelPreview.intent,
        "invalid",
        `edge preview did not stabilize: ${JSON.stringify(cancelPreview)}`,
      );
      assert.equal(
        cancelPreview.seam,
        "",
        "inner panel edge advertised its seam on the Canvas perimeter",
      );
      assert.notEqual(
        cancelPreview.targetSeam,
        "",
        "inner panel edge did not advertise its seam on the exact target panel",
      );
      await page.screenshot({
        path: path.join(artifacts, "messages-canvas-drag-preview-reduced.png"),
      });
      assert.deepEqual(
        await currentLayoutDocument(page),
        dragBaseline,
        "drag preview wrote persistent layout before drop",
      );
      await page.keyboard.press("Escape");
      await page.mouse.up();
      assert.deepEqual(
        await currentLayoutDocument(page),
        dragBaseline,
        "Escape did not restore the exact committed Canvas",
      );
      assert.equal(
        await page.evaluate(() =>
          window.__HUB_TEST__.canvasPanelNodes.every((node) =>
            document.contains(node),
          ),
        ),
        true,
        "drag preview remounted a conversation panel",
      );
      assert.deepEqual(
        await page
          .locator("[data-canvas-panel-container-id] .conversation-panel")
          .evaluateAll((elements) =>
            elements.map((element) => element.dataset.renderCount),
          ),
        rendersBeforeDrag,
        "drag pointer frames rerendered conversation content",
      );
      await page.evaluate(
        () =>
          new Promise((resolve) =>
            requestAnimationFrame(() =>
              requestAnimationFrame(() => resolve()),
            ),
          ),
      );

      const commitPreview = await dragCanvasPanel(
        page,
        "Ada",
        "Lin",
        "center",
        "commit",
      );
      assert.equal(
        commitPreview.intent,
        "center",
        `center preview did not stabilize: ${JSON.stringify(commitPreview)}`,
      );
      const dropDiagnostic = await page.evaluate((key) => ({
        announcement:
          document.querySelector(".canvas-drag-announcement")?.textContent,
        intent: document.querySelector(".canvas-viewport")?.dataset.dragIntent,
        edge: document.querySelector(".canvas-viewport")?.dataset.dragEdge,
        seam: document
          .querySelector(".canvas-viewport")
          ?.style.getPropertyValue("--canvas-seam-progress"),
        persistedRevision: JSON.parse(localStorage.getItem(key)).layoutRevision,
      }), `hub.ui-layout.v1.${encodeURIComponent(accountId)}`);
      assert.equal(
        dropDiagnostic.announcement,
        "Panel move committed.",
        `pointer drop did not commit: ${JSON.stringify(dropDiagnostic)}`,
      );
      await page.waitForFunction(
        ({ key, expectedRevision }) => {
          const serialized = localStorage.getItem(key);
          return (
            serialized !== null &&
            JSON.parse(serialized).layoutRevision === expectedRevision
          );
        },
        {
          key: `hub.ui-layout.v1.${encodeURIComponent(accountId)}`,
          expectedRevision: dragBaseline.layoutRevision + 1,
        },
      );
      const committedDrag = await currentLayoutDocument(page);
      assert.equal(
        committedDrag.layoutRevision,
        dragBaseline.layoutRevision + 1,
        "successful drop did not create exactly one layout write",
      );
      const beforeInvalid = structuredClone(committedDrag);
      await dragCanvasPanel(page, "Ada", "Lin", "invalid", "commit");
      assert.deepEqual(
        await currentLayoutDocument(page),
        beforeInvalid,
        "invalid drop advertised acceptance or committed",
      );
      await dragDockContactToCanvas(page, "Mira", "Lin", "left");
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        committedDrag.layoutRevision + 1,
      );
      const contactDrop = await currentLayoutDocument(page);
      assert.equal(
        Object.keys(
          contactDrop.messages.canvases[
            contactDrop.messages.lastDestination.canvasId
          ].panels,
        ).length,
        3,
        "Dock contact drop did not insert exactly one panel",
      );
      await dragDockContactToCanvas(page, "Ada", "Lin", "center");
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        contactDrop.layoutRevision + 1,
      );
      const duplicateDrop = await currentLayoutDocument(page);
      assert.equal(
        Object.keys(
          duplicateDrop.messages.canvases[
            duplicateDrop.messages.lastDestination.canvasId
          ].panels,
        ).length,
        3,
        "already-open Dock contact drop duplicated the conversation",
      );
      await page.evaluate(
        ({ contacts, revision }) => {
          window.__HUB_TEST__.setContacts(contacts, revision);
          window.__HUB_TEST__.emitStateChanged(revision);
        },
        {
          contacts: canvasState.snapshot.account.contacts.filter(
            (contact) => contact.accountId !== "e".repeat(64),
          ),
          revision: canvasState.snapshot.revision + 1,
        },
      );
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        duplicateDrop.layoutRevision + 1,
      );
      const reconciled = await currentLayoutDocument(page);
      assert.equal(
        Object.keys(
          reconciled.messages.canvases[
            reconciled.messages.lastDestination.canvasId
          ].panels,
        ).length,
        2,
        "relationship loss did not remove only the invalid Canvas panel",
      );
      await page.screenshot({
        path: path.join(
          artifacts,
          "messages-canvas-relationship-reconciled.png",
        ),
      });

      const switchedAccountId = "f".repeat(64);
      await page.evaluate(
        ({ switchedAccountId, revision }) => {
          window.__HUB_TEST__.setAccount(switchedAccountId, revision);
          window.__HUB_TEST__.emitStateChanged(revision);
        },
        {
          switchedAccountId,
          revision: canvasState.snapshot.revision + 2,
        },
      );
      await page.waitForFunction(
        async (expectedAccountId) => {
          const { uiLayoutStore } = await import(
            "/src/state/layout/uiLayoutStore.ts"
          );
          return (
            uiLayoutStore.getState().accountId === expectedAccountId &&
            uiLayoutStore.getState().hydration === "ready"
          );
        },
        switchedAccountId,
      );
      await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
      const switchedLayout = await currentLayoutDocument(page);
      assert.equal(switchedLayout.accountId, switchedAccountId);
      assert.deepEqual(
        switchedLayout.messages.canvasOrder,
        [],
        "account switch revealed another account's Canvas",
      );
      await page.screenshot({
        path: path.join(artifacts, "messages-canvas-account-isolated.png"),
      });
      await page.evaluate(
        ({ accountId, revision }) => {
          window.__HUB_TEST__.setAccount(accountId, revision);
          window.__HUB_TEST__.emitStateChanged(revision);
        },
        {
          accountId,
          revision: canvasState.snapshot.revision + 3,
        },
      );
      await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
      await page.getByRole("link", { name: "Messages", exact: true }).click();
      await page
        .getByRole("heading", { name: "Planning", exact: true })
        .waitFor();
      await writeFile(
        path.join(artifacts, "canvas-pointer-capture-trace.json"),
        `${JSON.stringify(
          {
            threshold: 6,
            dwellMs: 72,
            previewPersistenceWrites: 0,
            escapeRestoredExactTree: true,
            stablePanelNodes: true,
            pointerFrameRerenders: 0,
            successfulDropWrites: 1,
            invalidDropWrites: 0,
            dockContactInsertWrites: 1,
            duplicateContactResult: "focus-existing",
            reducedMotionSemanticParity: true,
            captureReleased: true,
            resizePreviewWrites: 0,
            resizeEscapeRestoredExactTree: true,
            resizePointerWrites: 1,
            resizeKeyboardWrites: 2,
            resizeFrameRerenders: 0,
            compactPreservedStandardWeights: true,
            restartRestoredGeometry: true,
            writeFailurePreservedCommittedTruth: true,
            writeRetryWrites: 1,
            relationshipLossNormalized: true,
            accountSwitchIsolated: true,
            appearancePreviewWrites: 0,
            appearanceCommitWrites: 1,
            appearanceSingleInspectorHost: true,
            appearanceStalePreviewRejected: true,
            appearanceResetRevealedInheritance: true,
            appearanceApplyCanvasExplicit: true,
            appearanceUndoRestoredLayer: true,
            inspectorWidthPreservedGeometry: true,
          },
          null,
          2,
        )}\n`,
      );
    } else if (name === "Operations") {
      await page.getByRole("button", { name: "Add panel", exact: true }).click();
      await page
        .locator(".canvas-empty-picker select")
        .selectOption({ label: "Ada" });
      await page
        .getByRole("button", { name: "Add panel", exact: true })
        .click();
      await page.getByRole("button", { name: "Focus Ada panel" }).waitFor();
      await page.setViewportSize({ width: 390, height: 844 });
      const compactSplitBaseline = await currentLayoutDocument(page);
      await page
        .getByRole("button", { name: "Focus Ada panel", exact: true })
        .click({ button: "right" });
      const compactSplit = page.getByRole("menuitem", {
        name: "Split right with Lin",
        exact: true,
      });
      await compactSplit.waitFor();
      const compactMenuBounds = await page
        .locator(".hub-context-menu")
        .evaluate((menu) => {
          const rect = menu.getBoundingClientRect();
          const viewport = window.visualViewport;
          return {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
            viewportLeft: viewport?.offsetLeft ?? 0,
            viewportTop: viewport?.offsetTop ?? 0,
            viewportRight:
              (viewport?.offsetLeft ?? 0) +
              (viewport?.width ?? window.innerWidth),
            viewportBottom:
              (viewport?.offsetTop ?? 0) +
              (viewport?.height ?? window.innerHeight),
          };
        });
      assert.ok(
        compactMenuBounds.left >= compactMenuBounds.viewportLeft &&
          compactMenuBounds.top >= compactMenuBounds.viewportTop &&
          compactMenuBounds.right <= compactMenuBounds.viewportRight &&
          compactMenuBounds.bottom <= compactMenuBounds.viewportBottom,
        `compact context menu escaped the visual viewport: ${JSON.stringify(compactMenuBounds)}`,
      );
      await compactSplit.click();
      await waitForPersistedLayoutRevision(
        page,
        accountId,
        compactSplitBaseline.layoutRevision + 1,
      );
      const compactSplitLayout = await currentLayoutDocument(page);
      assert.equal(
        Object.keys(
          compactSplitLayout.messages.canvases[
            compactSplitLayout.messages.lastDestination.canvasId
          ].panels,
        ).length,
        2,
        "compact context split did not preserve the full Canvas tree",
      );
      assert.equal(
        await page.locator("[data-canvas-panel-container-id]").count(),
        1,
        "compact context split mounted more than the selected panel",
      );
      await page.setViewportSize({ width: 1280, height: 800 });
    }
  }
  await page.screenshot({
    path: path.join(artifacts, "messages-canvas-many.png"),
  });
  const activeCanvasTab = page.getByRole("tab", {
    name: "Archive",
    exact: true,
  });
  await activeCanvasTab.focus();
  await page.keyboard.press("Home");
  await assertFocused(
    page,
    page.getByRole("tab", { name: "Classic", exact: true }),
    "Messages first view tab",
  );
  await page.keyboard.press("End");
  await assertFocused(page, activeCanvasTab, "Messages last view tab");

  await failNextLayoutWrite(page, "test_canvas_rename_write_failed");
  await openActiveCanvasAction(page, "Rename Canvas");
  const renameInput = page.getByLabel("Canvas name", { exact: true });
  await renameInput.fill("Uncommitted name");
  await page.getByRole("button", { name: "Save name", exact: true }).click();
  await page
    .getByRole("alert")
    .getByText("Canvas name could not be saved on this device.", { exact: true })
    .waitFor();
  assert.equal(
    await renameInput.inputValue(),
    "Uncommitted name",
    "failed Canvas rename closed or reset the editor",
  );
  assert.equal(
    (await currentLayoutDocument(page)).messages.canvases[
      (await currentLayoutDocument(page)).messages.lastDestination.canvasId
    ].name,
    "Archive",
    "failed Canvas rename changed committed layout",
  );
  await page.getByRole("button", { name: "Retry", exact: true }).click();
  await page.getByRole("heading", { name: "Uncommitted name", exact: true }).waitFor();
  await page.evaluate(async () => { const { uiLayoutStore } = await import("/src/state/layout/uiLayoutStore.ts"); globalThis.__canvasOriginalRename = uiLayoutStore.getState().renameCanvas; uiLayoutStore.setState({ async renameCanvas(canvasId, name) { const result = await globalThis.__canvasOriginalRename(canvasId, name); return result.status === "committed" ? { status: "noop", reason: "already_applied" } : result; } }); });
  await openActiveCanvasAction(page, "Rename Canvas");
  const recoveredRenameInput = page.getByLabel("Canvas name", { exact: true });
  await recoveredRenameInput.fill("Archive desk");
  await page.getByRole("button", { name: "Save name", exact: true }).click();
  await page
    .getByRole("heading", { name: "Archive desk", exact: true })
    .waitFor();
  await page.evaluate(async () => { const { uiLayoutStore } = await import("/src/state/layout/uiLayoutStore.ts"); uiLayoutStore.setState({ renameCanvas: globalThis.__canvasOriginalRename }); delete globalThis.__canvasOriginalRename; });
  await page.screenshot({
    path: path.join(artifacts, "messages-canvas-rename.png"),
  });

  const beforeMove = await currentLayoutDocument(page);
  const activeCanvasId = beforeMove.messages.lastDestination.canvasId;
  await openActiveCanvasAction(page, "Move Canvas backward");
  const afterMove = await currentLayoutDocument(page);
  assert.equal(
    afterMove.messages.canvasOrder.indexOf(activeCanvasId),
    beforeMove.messages.canvasOrder.indexOf(activeCanvasId) - 1,
    "completed Canvas reorder did not persist",
  );
  await page.screenshot({
    path: path.join(artifacts, "messages-canvas-reorder.png"),
  });

  await page.getByRole("tab", { name: "Planning", exact: true }).click();
  await page
    .getByRole("heading", { name: "Planning", exact: true })
    .waitFor();
  const compactCanvasBaseline = await currentLayoutDocument(page);
  const compactCanvasId =
    compactCanvasBaseline.messages.lastDestination.canvasId;
  const compactCanvasRoute = `/messages/canvases/${compactCanvasId}`;
  const compactCanvasPanelOrder = [];
  const collectCompactCanvasPanels = (node) => {
    if (node === null) return;
    if (node.type === "panel") {
      compactCanvasPanelOrder.push(node.instanceId);
      return;
    }
    node.children.forEach(collectCompactCanvasPanels);
  };
  collectCompactCanvasPanels(
    compactCanvasBaseline.messages.canvases[compactCanvasId].root,
  );
  await page.setViewportSize({ width: 390, height: 800 });
  await page
    .getByRole("heading", { name: "Planning", exact: true })
    .waitFor();
  assert.deepEqual(await productRouterState(page), {
    pathname: compactCanvasRoute,
    accountId,
  });
  assert.deepEqual(
    await page
      .getByLabel("Canvas panel", { exact: true })
      .locator("option")
      .evaluateAll((options) => options.map((option) => option.value)),
    compactCanvasPanelOrder,
    "Messages compact Canvas switcher lost tree leaf order",
  );
  for (const name of [
    "Create Canvas",
    "Customize Canvas appearance",
  ]) {
    assert.equal(
      await page.getByRole("button", { name, exact: true }).count(),
      1,
      `Messages compact Canvas lost ${name}`,
    );
  }
  assert.equal(await page.locator(".messages-canvas-actions-more").count(), 1, "Messages compact Canvas lost explicit actions menu");
  assert.equal(
    await page.locator('[data-region="stage"] [data-scope="messages-nav"]').count(),
    0,
    "Messages compact rendered the Messages nav inside the stage",
  );
  assert.deepEqual(
    await currentLayoutDocument(page),
    compactCanvasBaseline,
    "Messages compact Canvas transition wrote persisted layout",
  );
  await assertLayout(page, "Messages compact Canvas");
  await page.screenshot({
    path: path.join(artifacts, "messages-canvas-overflow-compact.png"),
    fullPage: false,
  });

  await page.setViewportSize({ width: 640, height: 800 });
  await page.waitForFunction(
    () =>
      document.querySelectorAll("[data-canvas-panel-container-id]").length === 2,
  );
  assert.equal(
    await page.getByLabel("Canvas panel", { exact: true }).count(),
    0,
    "640px incorrectly retained compact Canvas composition",
  );
  assert.equal(
    await page.locator('[data-region="stage"] [data-scope="messages-nav"]').count(),
    0,
    "640px rendered the Messages nav inside the stage",
  );
  assert.equal((await productRouterState(page)).pathname, compactCanvasRoute);
  assert.deepEqual(
    await currentLayoutDocument(page),
    compactCanvasBaseline,
    "640px Canvas transition wrote persisted layout",
  );

  await page.setViewportSize({ width: 1280, height: 800 });
  const restoredCanvasTab = page.getByRole("tab", {
    name: "Archive desk",
    exact: true,
  });
  if (await restoredCanvasTab.isVisible()) {
    await restoredCanvasTab.click();
  } else {
    await page.getByLabel("More Canvases", { exact: true }).click();
    await page.getByRole("link", { name: "Archive desk", exact: true }).click();
  }
  await page
    .getByRole("heading", { name: "Archive desk", exact: true })
    .waitFor();

  await openActiveCanvasAction(page, "Delete Canvas");
  const deleteFocusTarget = page.locator(`[data-focus-target="canvas:${activeCanvasId}"]`).first();
  await page
    .getByRole("heading", { name: "Delete this Canvas?", exact: true })
    .waitFor();
  await page
    .getByText("Messages and conversation history are not deleted.", {
      exact: true,
    })
    .waitFor();
  const deleteDialog = page.getByRole("dialog", {
    name: "Delete this Canvas?",
    exact: true,
  });
  await assertFocused(
    page,
    deleteDialog.getByRole("button", { name: "Close", exact: true }),
    "Canvas delete safe initial action",
  );
  await page.keyboard.press("Shift+Tab");
  await assertFocused(
    page,
    deleteDialog.getByRole("button", {
      name: "Delete Canvas",
      exact: true,
    }),
    "Canvas delete reverse Tab containment",
  );
  await page.keyboard.press("Tab");
  await assertFocused(
    page,
    deleteDialog.getByRole("button", { name: "Close", exact: true }),
    "Canvas delete forward Tab containment",
  );
  await page.locator(".dialog-backdrop").dispatchEvent("mousedown");
  await deleteDialog.waitFor({ state: "detached" });
  await assertFocused(page, deleteFocusTarget, "Canvas delete backdrop exact Canvas restoration");

  await openActiveCanvasAction(page, "Delete Canvas");
  await deleteDialog.waitFor();
  await page.keyboard.press("Escape");
  await deleteDialog.waitFor({ state: "detached" });
  await assertFocused(page, deleteFocusTarget, "Canvas delete Escape exact Canvas restoration");

  await openActiveCanvasAction(page, "Delete Canvas");
  await deleteDialog.waitFor();
  await page.evaluate(async () => {
    const { uiLayoutStore } = await import(
      "/src/state/layout/uiLayoutStore.ts"
    );
    globalThis.__canvasDeleteConfirmCount = 0;
    globalThis.__canvasDeleteOriginalDelete =
      uiLayoutStore.getState().deleteCanvas;
    uiLayoutStore.setState({
      deleteCanvas() {
        globalThis.__canvasDeleteConfirmCount += 1;
        return new Promise((resolve) => {
          globalThis.__resolveHeldCanvasDelete = resolve;
        });
      },
    });
  });
  const confirmDelete = deleteDialog.getByRole("button", {
    name: "Delete Canvas",
    exact: true,
  });
  await confirmDelete.click();
  await confirmDelete.waitFor();
  await page.waitForFunction(
    () =>
      document
        .querySelector('[role="dialog"] button[aria-busy="true"]')
        ?.hasAttribute("disabled") === true,
  );
  await confirmDelete.evaluate((button) => button.click());
  assert.equal(
    await page.evaluate(() => globalThis.__canvasDeleteConfirmCount),
    1,
    "destructive confirmation invoked its callback more than once",
  );
  await page.keyboard.press("Escape");
  await page.locator(".dialog-backdrop").dispatchEvent("mousedown");
  assert.equal(
    await deleteDialog.count(),
    1,
    "busy destructive modal was dismissed",
  );
  await page.evaluate(async () => {
    const { uiLayoutStore } = await import(
      "/src/state/layout/uiLayoutStore.ts"
    );
    uiLayoutStore.setState({
      deleteCanvas: globalThis.__canvasDeleteOriginalDelete,
    });
    globalThis.__resolveHeldCanvasDelete({
      status: "unavailable",
      reason: "superseded",
    });
    delete globalThis.__canvasDeleteOriginalDelete;
    delete globalThis.__resolveHeldCanvasDelete;
    delete globalThis.__canvasDeleteConfirmCount;
  });
  await page
    .getByRole("alert")
    .getByText(
      "Canvas deletion is no longer available. Close this dialog and try again.",
      { exact: true },
    )
    .waitFor();
  await deleteDialog.getByRole("button", { name: "Close", exact: true }).click();
  await deleteDialog.waitFor({ state: "detached" });
  await openActiveCanvasAction(page, "Delete Canvas");
  await deleteDialog.waitFor();
  await page.screenshot({
    path: path.join(artifacts, "messages-canvas-delete-confirmation.png"),
  });
  await page.evaluate(async () => {
    const { utilityStore } = await import(
      "/src/state/utility/utilityStore.ts"
    );
    const original = utilityStore.getState().closeModal;
    globalThis.__canvasDeleteCloseCount = 0;
    globalThis.__canvasDeleteCloseReasons = [];
    globalThis.__canvasDeleteOriginalClose = original;
    utilityStore.setState({
      closeModal(sessionId, reason) {
        globalThis.__canvasDeleteCloseCount += 1;
        globalThis.__canvasDeleteCloseReasons.push(reason);
        return original(sessionId, reason);
      },
    });
  });
  const routeBeforeFailedDelete = (await productRouterState(page)).pathname;
  const unrelatedFailure = await page.evaluate(async () => {
    const original = Storage.prototype.setItem;
    Storage.prototype.setItem = function failOneCanvasDelete(key, value) {
      Storage.prototype.setItem = original;
      if (String(key).startsWith("hub.ui-layout.v1.")) {
        throw new Error("test_canvas_delete_write_failed");
      }
      return original.call(this, key, value);
    };
    const { uiLayoutStore } = await import(
      "/src/state/layout/uiLayoutStore.ts"
    );
    return uiLayoutStore
      .getState()
      .createCanvas("retry-owner-canvas", "Retry owner");
  });
  assert.equal(
    unrelatedFailure.status,
    "failed",
    "unrelated layout failure did not remain pending before Canvas deletion",
  );
  assert.match(
    unrelatedFailure.retryToken,
    /^ui-layout-retry-\d+$/u,
    "storage failure did not expose its session-local retry identity",
  );
  await page
    .getByRole("button", { name: "Delete Canvas", exact: true })
    .last()
    .click();
  await page
    .getByRole("alert")
    .getByText(
      "Canvas could not be deleted from local layout storage. Try again.",
      { exact: true },
    )
    .waitFor();
  assert.equal(
    (await productRouterState(page)).pathname,
    routeBeforeFailedDelete,
    "failed Canvas deletion navigated away",
  );
  assert.notEqual(
    (await currentLayoutDocument(page)).messages.canvases[activeCanvasId],
    undefined,
    "failed Canvas deletion changed committed layout",
  );
  await page
    .getByRole("button", { name: "Retry deleting Canvas", exact: true })
    .click();
  await page
    .getByRole("heading", { name: "Archive desk", exact: true })
    .waitFor({ state: "detached" });
  assert.equal(
    (await currentLayoutDocument(page)).messages.canvases[activeCanvasId],
    undefined,
    "confirmed Canvas deletion did not persist",
  );
  assert.notEqual(
    (await currentLayoutDocument(page)).messages.canvases["retry-owner-canvas"],
    undefined,
    "delete retry misattributed unrelated durable layout recovery",
  );
  const closeEvidence = await page.evaluate(async () => {
    const { utilityStore } = await import(
      "/src/state/utility/utilityStore.ts"
    );
    const count = globalThis.__canvasDeleteCloseCount;
    const reasons = globalThis.__canvasDeleteCloseReasons;
    utilityStore.setState({
      closeModal: globalThis.__canvasDeleteOriginalClose,
    });
    delete globalThis.__canvasDeleteCloseCount;
    delete globalThis.__canvasDeleteCloseReasons;
    delete globalThis.__canvasDeleteOriginalClose;
    return {
      count,
      reasons,
      modalStatus: utilityStore.getState().modal.status,
    };
  });
  assert.deepEqual(
    closeEvidence,
    { count: 1, reasons: ["completed"], modalStatus: "closed" },
    "successful Canvas deletion did not use one completed modal close",
  );

  await page.reload();
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.getByRole("link", { name: "Messages", exact: true }).click();
  await page.getByText("This Canvas is blank", { exact: true }).waitFor();
  assert.match(
    (await productRouterState(page)).pathname,
    /^\/messages\/canvases\/canvas-/u,
    "bare Messages route did not restore safe Canvas destination",
  );
  await page.screenshot({
    path: path.join(artifacts, "messages-canvas-restart.png"),
  });

  await page.evaluate(async (peerAccountId) => {
    const { uiLayoutStore } = await import(
      "/src/state/layout/uiLayoutStore.ts"
    );
    await uiLayoutStore.getState().rememberClassicAccount(peerAccountId);
  }, "b".repeat(64));
  await navigateProductRouter(page, "/messages/classic", {
    state: { accountId },
  });
  await page
    .getByRole("heading", { name: "Choose an accepted person", exact: true })
    .waitFor();
  assert.equal(
    (await productRouterState(page)).pathname,
    "/messages/classic",
    "explicit Classic route lost to restoration preference",
  );
  await navigateProductRouter(
    page,
    `/messages/classic/${"b".repeat(64)}`,
    { state: { accountId } },
  );
  await page
    .getByRole("heading", { name: "Conversation with Ada", exact: true })
    .waitFor();
  assert.equal(
    await page.locator(".messages-route-header .hub-icon-button").count(),
    0,
    "Classic conversation retained redundant header icon actions",
  );
  await page
    .getByRole("button", { name: "Open Ada's profile", exact: true })
    .waitFor();
  const pointerCapabilities = await page.evaluate(() => ({
    pointerEvent: "PointerEvent" in window,
    pointerCapture:
      typeof HTMLElement.prototype.setPointerCapture === "function" &&
      typeof HTMLElement.prototype.releasePointerCapture === "function",
    resizeObserver: "ResizeObserver" in window,
    userAgent: navigator.userAgent,
  }));
  assert.equal(pointerCapabilities.pointerEvent, true);
  assert.equal(pointerCapabilities.pointerCapture, true);
  assert.equal(pointerCapabilities.resizeObserver, true);
  await writeFile(
    path.join(artifacts, "canvas-interaction-trace.json"),
    `${JSON.stringify(
      {
        keyboard: ["add-panel", "split-right"],
        focus: ["panel:Ada", "panel:Lin"],
        stablePanelKeys: true,
        pointerCapabilities,
      },
      null,
      2,
    )}\n`,
  );
  await context.close();
}

async function dragCanvasPanel(
  page,
  sourceName,
  targetName,
  intent,
  completion,
) {
  const source = page.getByRole("button", {
    name: `Drag ${sourceName} panel`,
    exact: true,
  });
  const sourceBox = await source.boundingBox();
  const targetBox = await page
    .getByRole("button", {
      name: `Focus ${targetName} panel`,
      exact: true,
    })
    .evaluate((element) => {
      const rect = element
        .closest("[data-canvas-panel-container-id]")
        .getBoundingClientRect();
      return {
        left: rect.left,
        top: rect.top,
        width: rect.width,
        height: rect.height,
      };
    });
  assert.ok(sourceBox, "Canvas drag source was not measurable");
  await page.mouse.move(
    sourceBox.x + sourceBox.width / 2,
    sourceBox.y + sourceBox.height / 2,
  );
  await page.mouse.down();
  const target =
    intent === "invalid"
      ? { x: -10, y: -10 }
      : intent === "left"
        ? { x: targetBox.left + 5, y: targetBox.top + targetBox.height / 2 }
        : {
            x: targetBox.left + targetBox.width / 2,
            y: targetBox.top + targetBox.height / 2,
          };
  await page.mouse.move(target.x, target.y, { steps: 2 });
  await page.waitForTimeout(90);
  await page.mouse.move(target.x + (intent === "invalid" ? 0 : 1), target.y);
  const preview = await page.evaluate((targetName) => {
    const target = [
      ...document.querySelectorAll("[data-canvas-panel-container-id]"),
    ].find((panel) =>
      panel.querySelector(
        `[aria-label="${CSS.escape(`Focus ${targetName} panel`)}"]`,
      ),
    );
    return {
      announcement:
        document.querySelector(".canvas-drag-announcement")?.textContent,
      intent: document.querySelector(".canvas-viewport")?.dataset.dragIntent,
      edge: document.querySelector(".canvas-viewport")?.dataset.dragEdge,
      seam: document
        .querySelector(".canvas-viewport")
        ?.style.getPropertyValue("--canvas-seam-progress"),
      targetSeam: target?.style.getPropertyValue("--canvas-seam-progress"),
      cancelReason:
        document.querySelector(".canvas-viewport")?.dataset.dragCancelReason,
    };
  }, targetName);
  if (completion === "commit") await page.mouse.up();
  return preview;
}

async function resizeCanvasBoundaryByPointer(
  page,
  deltaPixels,
  completion,
) {
  const handle = page
    .getByRole("separator", {
      name: "Resize adjacent Canvas panels",
      exact: true,
    })
    .first();
  const box = await handle.boundingBox();
  const orientation = await handle.getAttribute("aria-orientation");
  assert.ok(box, "Canvas resize handle was not measurable");
  const start = {
    x: box.x + box.width / 2,
    y: box.y + box.height / 2,
  };
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(
    orientation === "vertical" ? start.x + deltaPixels : start.x,
    orientation === "horizontal" ? start.y + deltaPixels : start.y,
    { steps: 4 },
  );
  if (completion === "commit") await page.mouse.up();
}

function createTinyPng() {
  const header = Buffer.alloc(13);
  header.writeUInt32BE(1, 0);
  header.writeUInt32BE(1, 4);
  header[8] = 8;
  header[9] = 6;
  const scanline = deflateSync(Buffer.from([0, 30, 90, 180, 255]));
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk("IHDR", header),
    pngChunk("IDAT", scanline),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

function pngChunk(type, data) {
  const name = Buffer.from(type, "ascii");
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length);
  const checksum = Buffer.alloc(4);
  checksum.writeUInt32BE(crc32(Buffer.concat([name, data])));
  return Buffer.concat([length, name, data, checksum]);
}

function crc32(data) {
  let crc = 0xffffffff;
  for (const byte of data) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

async function dragDockContactToCanvas(
  page,
  sourceName,
  targetName,
  edge,
) {
  const source = page.getByRole("button", {
    name: `Message ${sourceName} from Dock`,
    exact: true,
  });
  const sourceBox = await source.boundingBox();
  const targetBox = await page
    .getByRole("button", {
      name: `Focus ${targetName} panel`,
      exact: true,
    })
    .evaluate((element) => {
      const rect = element
        .closest("[data-canvas-panel-container-id]")
        .getBoundingClientRect();
      return {
        left: rect.left,
        top: rect.top,
        width: rect.width,
        height: rect.height,
      };
    });
  assert.ok(sourceBox, "Dock contact drag source was not measurable");
  await page.mouse.move(
    sourceBox.x + sourceBox.width / 2,
    sourceBox.y + sourceBox.height / 2,
  );
  await page.mouse.down();
  const target =
    edge === "center"
      ? {
          x: targetBox.left + targetBox.width / 2,
          y: targetBox.top + targetBox.height / 2,
        }
      : {
          x: targetBox.left + 5,
          y: targetBox.top + targetBox.height / 2,
        };
  await page.mouse.move(target.x, target.y, { steps: 2 });
  await page.waitForTimeout(90);
  await page.mouse.move(target.x + 1, target.y);
  await page.mouse.up();
}

async function waitForPersistedLayoutRevision(
  page,
  accountId,
  expectedRevision,
) {
  await page.waitForFunction(
    ({ key, revision }) => {
      const serialized = localStorage.getItem(key);
      return (
        serialized !== null &&
        JSON.parse(serialized).layoutRevision === revision
      );
    },
    {
      key: `hub.ui-layout.v1.${encodeURIComponent(accountId)}`,
      revision: expectedRevision,
    },
  );
}

async function exerciseMessageRouteEligibility(browser) {
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
    reducedMotion: "reduce",
  });
  await context.addInitScript(installTauriMock, mockState());
  const page = await context.newPage();
  await page.goto(url);
  const peopleHeading = page.getByRole("heading", {
    name: "People",
    exact: true,
  });
  await page.getByRole("link", { name: "People", exact: true }).click();
  await peopleHeading.waitFor();

  await page.getByRole("button", { name: "Message Ada", exact: true }).click();
  const conversationHeading = page.getByRole("heading", {
    name: "Conversation with Ada",
    exact: true,
  });
  await conversationHeading.waitFor();
  await page.getByText("Private message 12 from encrypted local history").waitFor();
  await assertFocused(
    page,
    conversationHeading,
    "accepted conversation heading",
  );
  assert.deepEqual(await productRouterState(page), {
    pathname: `/messages/classic/${"b".repeat(64)}`,
    accountId: "a".repeat(64),
  });
  assert.equal(
    await page.locator(".product-root").getAttribute("data-handoff-motion"),
    "static",
    "Messages ignored reduced motion",
  );
  assert.deepEqual(
    await page.evaluate(() => window.__HUB_TEST__.conversationPageCursors()),
    [null],
    "newest history did not use a null cursor",
  );
  await page.waitForFunction(
    () =>
      window.__HUB_TEST__
        .conversationReadCalls()
        .some((call) => call.archiveSeq === "11"),
  );
  assert.deepEqual(
    (await page.evaluate(() => window.__HUB_TEST__.conversationReadCalls())).at(
      -1,
    ),
    {
      peerAccountId: "b".repeat(64),
      archiveSeq: "11",
    },
    "visible incoming read-through changed archive sequence identity",
  );
  await page.screenshot({
    path: path.join(artifacts, "messages-accepted.png"),
  });
  await page.setViewportSize({ width: 390, height: 800 });
  await assertLayout(page, "Messages compact");
  assert.equal(
    await page.getByRole("button", {
      name: "Create Canvas",
      exact: true,
    }).count(),
    1,
    "Messages compact Classic lost Canvas creation",
  );
  const compactClassicAppearance = page.getByRole("button", {
    name: "Customize Classic appearance",
    exact: true,
  });
  const beforeCompactClassicAppearance = await currentLayoutDocument(page);
  await compactClassicAppearance.click();
  await page
    .getByRole("heading", { name: "Messages appearance", exact: true })
    .waitFor();
  assert.deepEqual(
    await currentLayoutDocument(page),
    beforeCompactClassicAppearance,
    "opening compact Classic appearance wrote persisted layout",
  );
  await page
    .getByRole("button", {
      name: "Close Messages appearance",
      exact: true,
    })
    .click();
  await assertFocused(
    page,
    compactClassicAppearance,
    "compact Classic appearance trigger",
  );
  assert.deepEqual(await productRouterState(page), {
    pathname: `/messages/classic/${"b".repeat(64)}`,
    accountId: "a".repeat(64),
  });
  assert.equal(
    await page.locator('[data-region="stage"] [data-scope="messages-nav"]').count(),
    0,
    "Messages compact Classic rendered the Messages nav inside the stage",
  );
  const compactViewBounds = await page.locator(".product-view").boundingBox();
  const compactConversationBounds = await page
    .locator(".messages-conversation")
    .boundingBox();
  assert.ok(
    compactViewBounds &&
      compactConversationBounds &&
      Math.abs(compactConversationBounds.x - compactViewBounds.x) <= 1 &&
      Math.abs(
        compactConversationBounds.x +
          compactConversationBounds.width -
          (compactViewBounds.x + compactViewBounds.width),
      ) <= 1,
    "Messages compact conversation retained outer horizontal padding",
  );
  const compactComposerBounds = await page
    .locator(".message-composer")
    .boundingBox();
  assert.ok(compactComposerBounds, "Messages compact composer is missing");
  assert.ok(
    compactComposerBounds.y >= 0 &&
      compactComposerBounds.y + compactComposerBounds.height <= 800,
    "Messages compact composer is outside the viewport",
  );
  await page.screenshot({
    path: path.join(artifacts, "messages-accepted-compact.png"),
    fullPage: false,
  });
  await page.getByRole("button", { name: "Collapse Dock" }).click();
  await page.getByRole("button", { name: "Expand Dock" }).waitFor();
  await page.waitForFunction(() =>
    document
      .querySelector(".product-shell")
      ?.classList.contains("mobile-dock-collapsed"),
  );
  await page.waitForFunction(
    () =>
      Math.abs(
        document.querySelector(".product-view")?.getBoundingClientRect().left ??
          Infinity,
      ) <= 1,
  );
  const collapsedDockBounds = await page.locator(".hub-dock").boundingBox();
  assert.ok(
    collapsedDockBounds && collapsedDockBounds.x < 0,
    "Messages compact Dock did not collapse off-screen",
  );
  const collapsedComposerBounds = await page
    .locator(".message-composer")
    .boundingBox();
  assert.ok(
    collapsedComposerBounds &&
      collapsedComposerBounds.x >= 0 &&
      collapsedComposerBounds.x + collapsedComposerBounds.width <= 390 &&
      collapsedComposerBounds.y >= 0 &&
      collapsedComposerBounds.y + collapsedComposerBounds.height <= 800,
    "Messages compact composer did not remain inside the reclaimed viewport",
  );
  await page.screenshot({
    path: path.join(artifacts, "messages-accepted-compact-collapsed.png"),
    fullPage: false,
  });
  await page.getByRole("button", { name: "Expand Dock" }).click();
  await page.getByRole("button", { name: "Collapse Dock" }).waitFor();

  await page.setViewportSize({ width: 1280, height: 800 });
  await page.evaluate(() => window.__HUB_TEST__.holdNextConversationPage());
  await page.getByRole("button", { name: "Load older messages" }).click();
  await page.getByText("Loading older messages", { exact: true }).waitFor();
  assert.equal(
    await page
      .getByRole("button", { name: "Loading older messages" })
      .isDisabled(),
    true,
    "older page stayed actionable while pending",
  );
  await page.evaluate(() => window.__HUB_TEST__.releaseNextConversationPage());
  await page.getByText("Private message 1 from encrypted local history").waitFor();
  assert.deepEqual(
    await page.evaluate(() => window.__HUB_TEST__.conversationPageCursors()),
    [null, "6"],
    "older history changed the backend cursor",
  );
  assert.ok(
    Number(
      (await page.locator(".message-timeline").getAttribute("data-anchor-delta")) ??
        "Infinity",
    ) <= 2,
    "older history moved the visible scroll anchor by more than 2 px",
  );
  assert.equal(
    await page.locator('[data-delivery-id="message-delivery-6"]').count(),
    1,
    "overlapping history page rendered duplicate delivery",
  );
  assert.equal(
    await page.getByText(/new messages? · Jump/).count(),
    0,
    "older history prepend counted as a new message",
  );
  await assertFocused(
    page,
    page.getByLabel("Conversation history on this device", { exact: true }),
    "history pagination boundary",
  );
  await page.screenshot({
    path: path.join(artifacts, "history-pagination.png"),
  });

  await page.locator(".message-timeline").evaluate((element) => {
    element.scrollTop = 0;
    element.dispatchEvent(new Event("scroll"));
  });
  await page.evaluate(
    ({ pages, revision }) => {
      window.__HUB_TEST__.setConversationPages(pages);
      window.__HUB_TEST__.setNetworkState("stopped", revision);
      window.__HUB_TEST__.emitStateChanged(revision);
    },
    {
      pages: conversationPageFixtures("b".repeat(64), 13),
      revision: 8,
    },
  );
  await page.getByText("Private message 13 from encrypted local history").waitFor();
  await page.getByRole("button", { name: "1 new message · Jump" }).waitFor();
  await page.screenshot({
    path: path.join(artifacts, "new-message-jump.png"),
  });
  await page.getByRole("button", { name: "1 new message · Jump" }).click();
  await page
    .getByRole("button", { name: "1 new message · Jump" })
    .waitFor({ state: "detached" });

  await page.locator(".message-timeline").evaluate((element) => {
    element.scrollTop = 0;
    element.dispatchEvent(new Event("scroll"));
  });
  await page.evaluate(
    ({ pages, revision }) => {
      window.__HUB_TEST__.setConversationPages(pages);
      window.__HUB_TEST__.setNetworkState("ready", revision);
      window.__HUB_TEST__.emitStateChanged(revision);
    },
    {
      pages: conversationPageFixturesWithIncomingBatch(
        "b".repeat(64),
        16,
        14,
      ),
      revision: 9,
    },
  );
  await page.getByText("Private message 16 from encrypted local history").waitFor();
  await page.getByRole("button", { name: "3 new messages · Jump" }).waitFor();

  await page.evaluate(
    async ({ accountId, pages, peerAccountId }) => {
      window.__HUB_TEST__.setConversationPages(pages);
      const { conversationQueryAdapter } = await import(
        "/src/features/messages/ConversationQueryAdapter.ts"
      );
      await conversationQueryAdapter.loadNewest(accountId, peerAccountId);
    },
    {
      accountId: "a".repeat(64),
      pages: conversationPageFixturesWithIncomingBatch(
        "b".repeat(64),
        16,
        14,
      ),
      peerAccountId: "b".repeat(64),
    },
  );
  assert.equal(
    await page.getByRole("button", { name: "3 new messages · Jump" }).count(),
    1,
    "duplicate refresh changed the unseen message delta",
  );

  await page.evaluate(
    async ({ accountId, pages, peerAccountId }) => {
      pages[0].response.messages[0].text = "Edited message identity";
      window.__HUB_TEST__.setConversationPages(pages);
      const { conversationQueryAdapter } = await import(
        "/src/features/messages/ConversationQueryAdapter.ts"
      );
      await conversationQueryAdapter.loadNewest(accountId, peerAccountId);
    },
    {
      accountId: "a".repeat(64),
      pages: conversationPageFixturesWithIncomingBatch(
        "b".repeat(64),
        16,
        14,
      ),
      peerAccountId: "b".repeat(64),
    },
  );
  await page.getByText("Edited message identity", { exact: true }).waitFor();
  assert.equal(
    await page.getByRole("button", { name: "3 new messages · Jump" }).count(),
    1,
    "message edit changed the unseen message delta",
  );

  await page.locator(".message-timeline").evaluate((element) => {
    element.scrollTop = element.scrollHeight;
    element.dispatchEvent(new Event("scroll"));
  });
  await page
    .getByRole("button", { name: "3 new messages · Jump" })
    .waitFor({ state: "detached" });

  await page.evaluate(
    async ({ accountId, pages, peerAccountId }) => {
      window.__HUB_TEST__.setConversationPages(pages);
      const { conversationQueryAdapter } = await import(
        "/src/features/messages/ConversationQueryAdapter.ts"
      );
      await conversationQueryAdapter.loadNewest(accountId, peerAccountId);
    },
    {
      accountId: "a".repeat(64),
      pages: conversationPageFixtures("b".repeat(64), 17),
      peerAccountId: "b".repeat(64),
    },
  );
  await page.getByText("Private message 17 from encrypted local history").waitFor();
  assert.ok(
    await page.locator(".message-timeline").evaluate(
      (element) =>
        element.scrollHeight - element.scrollTop - element.clientHeight <= 2,
    ),
    "near-bottom arrival did not auto-scroll",
  );
  assert.equal(
    await page.getByText(/new messages · Jump/).count(),
    0,
    "near-bottom arrival showed Jump",
  );

  await page.evaluate(() => {
    window.__HUB_TEST__.failNext(
      "get_conversation_page",
      "message_history_failed",
    );
    window.__HUB_TEST__.setNetworkState("stopped", 10);
    window.__HUB_TEST__.emitStateChanged(10);
  });
  await page
    .getByText(
      "New history could not be refreshed. Existing messages remain available.",
      { exact: true },
    )
    .waitFor();
  await page.getByText("Private message 17 from encrypted local history").waitFor();
  await page.screenshot({
    path: path.join(artifacts, "history-refresh-degraded.png"),
  });

  await navigateProductRouter(page, -1);
  await peopleHeading.waitFor();
  await assertFocused(page, peopleHeading, "Messages back destination");

  await page.evaluate(() => {
    window.__HUB_TEST__.setConversationPages([
      {
        beforeSeq: null,
        response: {
          revision: 10,
          messages: [],
          nextBeforeSeq: null,
          readThroughSeq: null,
        },
      },
    ]);
    window.__HUB_TEST__.holdNextConversationPage();
  });
  await page.evaluate(async () => {
    const { conversationStore } = await import(
      "/src/features/messages/conversationStore.ts"
    );
    conversationStore.getState().reset();
  });
  await navigateProductRouter(page, `/messages/classic/${"b".repeat(64)}`, {
    state: { accountId: "a".repeat(64) },
  });
  await page
    .getByLabel("Loading conversation history", { exact: true })
    .waitFor();
  await page.screenshot({
    path: path.join(artifacts, "messages-history-loading.png"),
  });
  await page.evaluate(() => window.__HUB_TEST__.releaseNextConversationPage());
  await page
    .getByText("No messages in this device's history.", { exact: true })
    .waitFor();
  await page.screenshot({
    path: path.join(artifacts, "messages-history-empty.png"),
  });

  await page.evaluate(
    async ({ accountId, pages, peerAccountId }) => {
      window.__HUB_TEST__.setConversationPages(pages);
      const { conversationQueryAdapter } = await import(
        "/src/features/messages/ConversationQueryAdapter.ts"
      );
      await conversationQueryAdapter.loadNewest(accountId, peerAccountId);
    },
    {
      accountId: "a".repeat(64),
      pages: conversationTallPageFixture("b".repeat(64), 40),
      peerAccountId: "b".repeat(64),
    },
  );
  await page.getByText("Private message 40 from encrypted local history").waitFor();
  assert.ok(
    await page.locator(".message-timeline").evaluate(
      (element) =>
        element.scrollHeight - element.scrollTop - element.clientHeight <= 2,
    ),
    "first overflowing history batch did not follow the newest edge",
  );
  assert.equal(
    await page.getByText(/new messages? · Jump/).count(),
    0,
    "first overflowing history batch showed an unseen-message Jump",
  );

  await page.getByRole("link", { name: "People", exact: true }).click();
  await peopleHeading.waitFor();
  await page.evaluate(
    async ({ pages }) => {
      const { conversationStore } = await import(
        "/src/features/messages/conversationStore.ts"
      );
      conversationStore.getState().reset();
      window.__HUB_TEST__.setConversationPages(pages);
      window.__HUB_TEST__.failNext(
        "get_conversation_page",
        "message_history_failed",
      );
    },
    { pages: conversationPageFixtures("b".repeat(64), 14) },
  );
  await navigateProductRouter(page, `/messages/classic/${"b".repeat(64)}`, {
    state: { accountId: "a".repeat(64) },
  });
  await page
    .getByText(
      "Conversation history could not be loaded on this device.",
      { exact: true },
    )
    .waitFor();
  await page.screenshot({
    path: path.join(artifacts, "messages-history-error.png"),
  });
  await page.getByRole("button", { name: "Retry history" }).click();
  await page.getByText("Private message 14 from encrypted local history").waitFor();
  await page.getByRole("link", { name: "People", exact: true }).click();
  await peopleHeading.waitFor();

  for (const [label, peerAccountId] of [
    ["pending", "c".repeat(64)],
    ["blocked", "9".repeat(64)],
    ["removed", "7".repeat(64)],
  ]) {
    await navigateProductRouter(page, `/messages/classic/${peerAccountId}`, {
      state: { accountId: "a".repeat(64) },
    });
    await peopleHeading.waitFor();
    assert.equal(
      (await productRouterState(page)).pathname,
      "/people",
      `${label} target escaped to a conversation`,
    );
    await page.screenshot({
      path: path.join(artifacts, `messages-${label}-safe-route.png`),
    });
  }

  await navigateProductRouter(page, `/messages/classic/${"b".repeat(64)}`, {
    state: { accountId: "a".repeat(64) },
  });
  await conversationHeading.waitFor();
  await page.evaluate(() => {
    window.__HUB_TEST__.setNetworkState("stopped", 11);
    window.__HUB_TEST__.emitStateChanged(11);
  });
  await conversationHeading.waitFor();
  assert.equal(
    (await productRouterState(page)).pathname,
    `/messages/classic/${"b".repeat(64)}`,
    "coarse network state blocked device-local conversation eligibility",
  );

  await page.evaluate((peerAccountId) => {
    window.__HUB_TEST__.setContacts(
      [
        {
          accountId: peerAccountId,
          state: "blocked",
          requestId: null,
          canAccept: false,
          canIgnore: false,
          canBlock: false,
          profile: {
            displayName: "Ada",
            about: "Distributed systems",
            status: "Ready",
            hasAvatar: false,
            revision: 3,
          },
        },
      ],
      12,
    );
    window.__HUB_TEST__.emitStateChanged(12);
  }, "b".repeat(64));
  await peopleHeading.waitFor();
  await assertFocused(page, peopleHeading, "stale conversation safe route");
  assert.equal(
    (await productRouterState(page)).pathname,
    "/people",
    "relationship loss left stale conversation open",
  );
  await page.screenshot({
    path: path.join(artifacts, "messages-relationship-lost-safe-route.png"),
  });
  await context.close();
}

async function exerciseMessageDelivery(browser) {
  const peerAccountId = "b".repeat(64);
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 900 },
  });
  await context.addInitScript(installTauriMock, mockState());
  const page = await context.newPage();
  await page.goto(url);
  await page.getByRole("link", { name: "Messages", exact: true }).click();
  await page.getByRole("link", { name: "Open conversation with Ada" }).click();
  await page
    .getByRole("heading", { name: "Conversation with Ada", exact: true })
    .waitFor();
  const firstPageRows = page.locator(".messages-conversation .message-row");
  await firstPageRows.first().waitFor();
  assert.equal(await firstPageRows.count(), 7, "newest conversation page was incomplete");
  assert.match(
    await page.locator(".messages-conversation .message-list").innerText(),
    /Private message 12 from encrypted local history/u,
    "newest conversation message was not rendered",
  );
  assert.ok(
    (await page.locator('.message-row:not([data-message-group="single"])').count()) >
      0,
    "consecutive messages did not form visual groups",
  );
  const composer = page.getByRole("textbox", { name: "Message draft" });
  const send = page.getByRole("button", { name: "Send", exact: true });

  await composer.fill("a".repeat(16_385));
  assert.equal(await send.isDisabled(), true);
  assert.equal(
    await page.evaluate(() => window.__HUB_TEST__.sendPacketCalls().length),
    0,
    "16385-byte draft reached backend invoke",
  );

  await composer.fill("a".repeat(16_384));
  assert.equal(await send.isEnabled(), true);
  await send.click();
  await page.waitForFunction(
    () => window.__HUB_TEST__.sendPacketCalls().length === 1,
  );
  const boundaryCall = (
    await page.evaluate(() => window.__HUB_TEST__.sendPacketCalls())
  )[0];
  assert.equal(boundaryCall.contentType, "text/plain; charset=utf-8");
  assert.equal(boundaryCall.payload.length, 16_384);

  await composer.fill("Keep this draft after failure");
  await page.evaluate(() =>
    window.__HUB_TEST__.failNext("send_packet", "packet_delivery_failed"),
  );
  await send.click();
  await page
    .getByText("Message send failed. Your draft is still here.", {
      exact: true,
    })
    .waitFor();
  assert.equal(
    await composer.inputValue(),
    "Keep this draft after failure",
    "failed send cleared draft",
  );

  const queuedMessage = {
    ...messageHistoryFixture(peerAccountId, 20),
    direction: "outgoing",
    deliveryId: "queued-delivery",
    packetId: "queued-packet",
    text: "Queued message evidence",
  };
  await page.evaluate(
    ({ outcome }) => window.__HUB_TEST__.setNextPacketOutcome(outcome),
    {
      outcome: {
        deliveryId: queuedMessage.deliveryId,
        packetId: queuedMessage.packetId,
        deliveryPath: "mailbox_submitted",
        receiptVerified: false,
        outboxPending: true,
        historyMessage: queuedMessage,
      },
    },
  );
  await composer.fill(queuedMessage.text);
  await send.click();
  await page.getByText(queuedMessage.text, { exact: true }).waitFor();
  assert.equal(
    await page
      .locator(`[data-delivery-id="${queuedMessage.deliveryId}"]`)
      .locator(".message-delivery-orb")
      .count(),
    1,
    "queued delivery omitted its bounded orb",
  );
  await page
    .getByText("Submitted to mailbox · Queued", { exact: true })
    .waitFor();
  assert.equal(
    await page.getByText("Receipt verified", { exact: true }).count(),
    0,
    "mailbox submission rendered verified delivery",
  );
  await page.screenshot({
    path: path.join(artifacts, "delivery-queued.png"),
  });

  const degradedMessage = {
    ...messageHistoryFixture(peerAccountId, 21),
    direction: "outgoing",
    deliveryId: "degraded-delivery",
    packetId: "degraded-packet",
    text: "Degraded message evidence",
  };
  await page.evaluate(
    ({ outcome }) => window.__HUB_TEST__.setNextPacketOutcome(outcome),
    {
      outcome: {
        deliveryId: degradedMessage.deliveryId,
        packetId: degradedMessage.packetId,
        deliveryPath: "deferred",
        receiptVerified: false,
        outboxPending: true,
        deliveryStateDegraded: true,
        historyMessage: degradedMessage,
      },
    },
  );
  await composer.fill(degradedMessage.text);
  await send.click();
  await page
    .getByText("Delivery state could not be fully refreshed", { exact: true })
    .waitFor();
  await page.screenshot({
    path: path.join(artifacts, "delivery-degraded.png"),
  });

  const verifiedMessage = {
    ...messageHistoryFixture(peerAccountId, 22),
    direction: "outgoing",
    deliveryId: "verified-delivery",
    packetId: "verified-packet",
    text: "Verified message evidence",
  };
  await page.evaluate(
    ({ outcome }) => window.__HUB_TEST__.setNextPacketOutcome(outcome),
    {
      outcome: {
        deliveryId: verifiedMessage.deliveryId,
        packetId: verifiedMessage.packetId,
        deliveryPath: "direct_receipt",
        receiptVerified: true,
        outboxPending: false,
        historyMessage: verifiedMessage,
      },
    },
  );
  await composer.fill(verifiedMessage.text);
  await send.click();
  await page.getByText("Receipt verified", { exact: true }).waitFor();
  assert.equal(
    await page
      .locator(`[data-delivery-id="${verifiedMessage.deliveryId}"]`)
      .locator(".message-delivery-orb")
      .evaluate((element) => getComputedStyle(element).animationName),
    "none",
    "verified delivery retained continuous motion",
  );
  await page.screenshot({
    path: path.join(artifacts, "delivery-verified.png"),
  });

  const pendingActivity = activityFixture("message-delivery-12", {
    packetId: "message-packet-12",
    peerAccountId,
    state: "pending",
  });
  await page.evaluate(
    ({ item, revision }) => {
      window.__HUB_TEST__.setActivity([item], [], revision);
      window.__HUB_TEST__.emitStateChanged(revision);
    },
    { item: pendingActivity, revision: 8 },
  );
  await page
    .getByText("Waiting for a verified receipt", { exact: true })
    .waitFor();
  await page.screenshot({
    path: path.join(artifacts, "delivery-pending.png"),
  });
  await page.getByRole("button", { name: "Retry delivery" }).click();
  await page.waitForFunction(
    () => window.__HUB_TEST__.deliveryActionCalls().length > 0,
  );
  assert.deepEqual(
    (await page.evaluate(() => window.__HUB_TEST__.deliveryActionCalls())).at(
      -1,
    ),
    {
      command: "retry_delivery",
      peerAccountId,
      deliveryId: "message-delivery-12",
    },
  );

  await page.evaluate(
    ({ item, revision }) => {
      window.__HUB_TEST__.setActivity(
        [{ ...item, state: "failed" }],
        [],
        revision,
      );
      window.__HUB_TEST__.emitStateChanged(revision);
    },
    { item: pendingActivity, revision: 9 },
  );
  await page
    .getByText("Delivery needs attention", { exact: true })
    .waitFor();
  assert.equal(
    await page.getByRole("button", { name: "Retry delivery" }).count(),
    0,
    "failed Activity state exposed unsupported retry",
  );
  await page.screenshot({
    path: path.join(artifacts, "delivery-failed.png"),
  });

  await page.evaluate(() => {
    window.__HUB_TEST__.failNext(
      "get_recent_activity",
      "store_unavailable",
    );
    window.__HUB_TEST__.setNetworkState("ready", 10);
    window.__HUB_TEST__.emitStateChanged(10);
  });
  await page
    .getByText(
      "Delivery activity could not be refreshed. Unproven messages remain neutral.",
      { exact: true },
    )
    .waitFor();
  await page.screenshot({
    path: path.join(artifacts, "delivery-refresh-degraded.png"),
  });

  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  await page.evaluate(() => {
    window.__HUB_TEST__.setActivity([], [], 11);
    window.__HUB_TEST__.emitStateChanged(11);
  });
  await page.getByRole("link", { name: "Messages", exact: true }).click();
  await page
    .getByRole("heading", { name: "Conversation with Ada", exact: true })
    .waitFor();
  await page.getByText(verifiedMessage.text, { exact: true }).waitFor();
  assert.equal(
    await page
      .locator(`[data-delivery-id="${verifiedMessage.deliveryId}"]`)
      .locator(".message-delivery")
      .count(),
    0,
    "restart invented delivery indicator without projection",
  );
  await page.screenshot({
    path: path.join(artifacts, "delivery-neutral-restart.png"),
  });

  const secondPeer = "c".repeat(64);
  const secondPeerMessage = {
    ...messageHistoryFixture(secondPeer, 30),
    direction: "outgoing",
    deliveryId: "second-peer-delivery",
    packetId: "second-peer-packet",
    text: "Second peer neutral projection",
  };
  await page.evaluate(
    ({ contacts, item, revision }) => {
      window.__HUB_TEST__.setActivity([item], [], revision);
      window.__HUB_TEST__.holdNextRecentActivity();
      window.__HUB_TEST__.setContacts(contacts, revision);
      window.__HUB_TEST__.emitStateChanged(revision);
    },
    {
      contacts: [
        {
          accountId: peerAccountId,
          state: "accepted",
          requestId: null,
          canAccept: false,
          canIgnore: false,
          canBlock: true,
          profile: {
            displayName: "Ada",
            about: null,
            status: null,
            hasAvatar: false,
            revision: 3,
          },
        },
        {
          accountId: secondPeer,
          state: "accepted",
          requestId: null,
          canAccept: false,
          canIgnore: false,
          canBlock: true,
          profile: {
            displayName: "Mert",
            about: null,
            status: null,
            hasAvatar: false,
            revision: 2,
          },
        },
      ],
      item: pendingActivity,
      revision: 12,
    },
  );
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page
    .getByRole("button", { name: "Message Mert", exact: true })
    .waitFor();
  await page.evaluate(
    ({ message }) => {
      window.__HUB_TEST__.setConversationPages([
        {
          beforeSeq: null,
          response: {
            revision: 12,
            messages: [message],
            nextBeforeSeq: null,
            readThroughSeq: null,
          },
        },
      ]);
    },
    { message: secondPeerMessage },
  );
  await page
    .getByRole("button", { name: "Message Mert", exact: true })
    .click();
  await page.getByText(secondPeerMessage.text, { exact: true }).waitFor();
  await page.evaluate(() => window.__HUB_TEST__.releaseNextRecentActivity());
  await page
    .getByText("Refreshing delivery facts", { exact: true })
    .waitFor({ state: "detached" });
  assert.equal(
    await page
      .locator(`[data-delivery-id="${secondPeerMessage.deliveryId}"]`)
      .locator(".message-delivery")
      .count(),
    0,
    "late prior-peer Activity mutated new delivery projection",
  );
  await page.screenshot({
    path: path.join(artifacts, "delivery-stale-target-neutral.png"),
  });
  await context.close();
}

async function exerciseMessageControls(browser) {
  const peerAccountId = "b".repeat(64);
  const accountId = "a".repeat(64);
  const clearContext = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await clearContext.addInitScript(installTauriMock, mockState());
  const clearPage = await clearContext.newPage();
  await clearPage.goto(url);
  await clearPage.getByRole("link", { name: "Messages", exact: true }).click();
  await clearPage
    .getByRole("link", { name: "Open conversation with Ada" })
    .click();
  const conversationHeading = clearPage.getByRole("heading", {
    name: "Conversation with Ada",
    exact: true,
  });
  await conversationHeading.waitFor();
  const profileTrigger = clearPage.getByRole("button", {
    name: "Open Ada's profile",
    exact: true,
  });
  await profileTrigger.click();
  const profileDrawer = clearPage.getByRole("complementary", {
    name: "Ada",
    exact: true,
  });
  await profileDrawer.waitFor();
  assert.equal(
    await profileDrawer.evaluate((drawer) => getComputedStyle(drawer).opacity),
    "1",
    "profile drawer faded its backing surface",
  );
  await profileDrawer
    .getByText("Distributed systems", { exact: true })
    .waitFor();
  await profileDrawer.getByText("Ready", { exact: true }).waitFor();
  await profileDrawer.getByText(peerAccountId, { exact: true }).waitFor();
  assert.equal(
    await profileDrawer.locator("img").count(),
    0,
    "profile drawer invented avatar bytes",
  );
  await clearPage.screenshot({
    path: path.join(artifacts, "profile-drawer.png"),
  });
  await profileDrawer
    .getByRole("button", { name: "Close", exact: true })
    .click();
  await assertFocused(clearPage, profileTrigger, "profile drawer close");

  await clearPage.setViewportSize({ width: 390, height: 800 });
  await profileTrigger.click();
  const compactProfileBounds = await profileDrawer.boundingBox();
  assert.ok(
    compactProfileBounds &&
      Math.abs(
        compactProfileBounds.x + compactProfileBounds.width / 2 - 195,
      ) <= 2 &&
      Math.abs(
        compactProfileBounds.y + compactProfileBounds.height / 2 - 400,
      ) <= 2,
    "compact conversation profile did not open as a centered modal",
  );
  await clearPage.screenshot({
    path: path.join(artifacts, "profile-modal-compact.png"),
    fullPage: false,
  });
  await profileDrawer
    .getByRole("button", { name: "Close", exact: true })
    .click();
  await clearPage.setViewportSize({ width: 1280, height: 800 });

  await profileTrigger.click();
  await clearPage
    .getByRole("button", {
      name: "Clear history on this device",
      exact: true,
    })
    .click();
  const clearDialog = clearPage.getByRole("dialog", {
    name: "Clear history on this device?",
    exact: true,
  });
  await clearDialog.waitFor();
  await assertFocused(
    clearPage,
    clearDialog.getByRole("button", { name: "Close", exact: true }),
    "clear conversation safe initial action",
  );
  await clearDialog
    .getByText(
      "This removes this conversation history and read state from this device only.",
      { exact: true },
    )
    .waitFor();
  await clearDialog
    .getByText(
      "It does not remove the other person's copy or history stored on another device.",
      { exact: true },
    )
    .waitFor();
  await clearPage.screenshot({
    path: path.join(artifacts, "clear-this-device.png"),
  });
  await clearDialog
    .getByRole("button", { name: "Clear this device", exact: true })
    .click();
  await clearPage
    .getByText("No messages in this device's history.", { exact: true })
    .waitFor();
  assert.deepEqual(
    await clearPage.evaluate(() => window.__HUB_TEST__.conversationClearCalls()),
    [{ peerAccountId }],
    "local clear changed peer identity",
  );
  await assertFocused(
    clearPage,
    profileTrigger,
    "local clear profile trigger",
  );
  await clearContext.close();

  const blockContext = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await blockContext.addInitScript(installTauriMock, mockState());
  const blockPage = await blockContext.newPage();
  await blockPage.goto(url);
  await blockPage.getByRole("link", { name: "Messages", exact: true }).click();
  await blockPage
    .getByRole("link", { name: "Open conversation with Ada" })
    .click();
  await blockPage
    .getByRole("heading", {
      name: "Conversation with Ada",
      exact: true,
    })
    .waitFor();
  const archiveCount = await blockPage.evaluate(
    () => window.__HUB_TEST__.conversationMessageCount(),
  );
  await blockPage
    .getByRole("button", {
      name: "Open Ada's profile",
      exact: true,
    })
    .click();
  await blockPage
    .getByRole("button", { name: "Block person", exact: true })
    .click();
  const peopleHeading = blockPage.getByRole("heading", {
    name: "People",
    exact: true,
  });
  await peopleHeading.waitFor();
  await assertFocused(blockPage, peopleHeading, "post-block safe route");
  assert.equal(
    (await productRouterState(blockPage)).pathname,
    "/people",
    "block left conversation route eligible",
  );
  assert.equal(
    await blockPage.evaluate(
      () => window.__HUB_TEST__.conversationMessageCount(),
    ),
    archiveCount,
    "block erased backend conversation archive",
  );
  await blockPage.screenshot({
    path: path.join(artifacts, "messages-block-safe-route.png"),
  });
  await blockContext.close();
}

function conversationPageFixtures(peerAccountId, newestSequence) {
  const newest = [];
  for (
    let sequence = newestSequence;
    sequence >= Math.max(6, newestSequence - 7);
    sequence -= 1
  ) {
    newest.push(messageHistoryFixture(peerAccountId, sequence));
  }
  return [
    {
      beforeSeq: null,
      response: {
        revision: 0,
        messages: newest,
        nextBeforeSeq: "6",
        readThroughSeq: "11",
      },
    },
    {
      beforeSeq: "6",
      response: {
        revision: 0,
        messages: [6, 5, 4, 3, 2, 1].map((sequence) =>
          messageHistoryFixture(peerAccountId, sequence),
        ),
        nextBeforeSeq: null,
        readThroughSeq: "11",
      },
    },
  ];
}

function conversationPageFixturesWithIncomingBatch(
  peerAccountId,
  newestSequence,
  incomingFromSequence,
) {
  const pages = conversationPageFixtures(peerAccountId, newestSequence);
  pages[0].response.messages = pages[0].response.messages.map((message) =>
    Number(message.archiveSeq) >= incomingFromSequence
      ? { ...message, direction: "incoming" }
      : message,
  );
  return pages;
}

function conversationTallPageFixture(peerAccountId, newestSequence) {
  return [
    {
      beforeSeq: null,
      response: {
        revision: 0,
        messages: Array.from({ length: newestSequence }, (_, index) =>
          messageHistoryFixture(peerAccountId, newestSequence - index),
        ),
        nextBeforeSeq: null,
        readThroughSeq: null,
      },
    },
  ];
}

function messageHistoryFixture(peerAccountId, sequence) {
  return {
    direction: sequence % 3 === 0 ? "outgoing" : "incoming",
    peerAccountId,
    deliveryId: `message-delivery-${sequence}`,
    packetId: `message-packet-${sequence}`,
    createdAtMs: 1_784_900_000_000 + sequence * 60_000,
    admittedAtMs: 1_784_900_000_500 + sequence * 60_000,
    archiveSeq: String(sequence),
    text: `Private message ${sequence} from encrypted local history`,
  };
}

async function assertLayout(page, label) {
  const result = await page.evaluate(() => {
    const sidebar = document.querySelector(".hub-dock")?.getBoundingClientRect();
    const view = document.querySelector(".product-view")?.getBoundingClientRect();
    return {
      viewport: window.innerWidth,
      documentWidth: document.documentElement.scrollWidth,
      bodyWidth: document.body.scrollWidth,
      sidebar: sidebar && { left: sidebar.left, right: sidebar.right, top: sidebar.top, bottom: sidebar.bottom },
      view: view && { left: view.left, right: view.right, top: view.top, bottom: view.bottom },
    };
  });
  assert.ok(result.sidebar && result.view, `${label}: shell regions missing`);
  assert.ok(result.documentWidth <= result.viewport + 1, `${label}: document overflow`);
  assert.ok(result.bodyWidth <= result.viewport + 1, `${label}: body overflow`);
  if (result.viewport > 640) {
    assert.ok(result.sidebar.right <= result.view.left + 1, `${label}: sidebar overlaps view`);
  } else {
    assert.ok(result.sidebar.right <= result.view.left + 1, `${label}: left Dock overlaps mobile view`);
  }
}

async function assertTruthfulHome(page) {
  const text = await page.locator(".home-surface").innerText();
  for (const unsupported of ["Spaces", "Files", "Apps"]) {
    assert.equal(
      text.includes(unsupported),
      false,
      `Home exposed unsupported ${unsupported} surface`,
    );
  }
  assert.equal(
    /\b(?:connected|healthy|online)\b/iu.test(text),
    false,
    "Home inferred connected, healthy, or online state",
  );
  assert.match(text, /Network runtime is running/u);
  await page
    .locator(".home-runtime .hub-visually-hidden")
    .filter({ hasText: "does not prove peer availability" })
    .waitFor();
}

async function assertFocused(page, locator, label) {
  await page.waitForFunction(
    (element) => document.activeElement === element,
    await locator.elementHandle(),
    { timeout: 1_000 },
  ).catch(() => assert.fail(`${label} did not regain focus`));
}

async function assertFoundationFonts(page) {
  const fonts = await page.evaluate(async () => {
    await Promise.all([
      document.fonts.load('22px "Monda"', "ÇĞİÖŞÜ çğıöşü"),
      document.fonts.load('15px "Fira Code"', "ÇĞİÖŞÜ çğıöşü"),
    ]);
    return {
      heading: getComputedStyle(document.querySelector("h1")).fontFamily,
      body: getComputedStyle(document.body).fontFamily,
      mondaLoaded: document.fonts.check('22px "Monda"', "ÇĞİÖŞÜ çğıöşü"),
      firaLoaded: document.fonts.check('15px "Fira Code"', "ÇĞİÖŞÜ çğıöşü"),
    };
  });
  assert.match(fonts.heading, /Monda/, "heading does not use Monda");
  assert.match(fonts.body, /Fira Code/, "body does not use Fira Code");
  assert.equal(fonts.mondaLoaded, true, "Monda Turkish glyph fixture did not load");
  assert.equal(fonts.firaLoaded, true, "Fira Code Turkish glyph fixture did not load");
}

async function assertNoTextClipping(page, label) {
  const wrappingButtons = await page.evaluate(() =>
    [...document.querySelectorAll("button")]
      .filter(
        (button) =>
          button.textContent?.trim() &&
          getComputedStyle(button).whiteSpace !== "nowrap",
      )
      .map((button) => ({
        className: button.className,
        text: button.textContent?.trim().slice(0, 80),
      })),
  );
  assert.deepEqual(
    wrappingButtons,
    [],
    `${label}: button text can wrap`,
  );
  const clipped = await page.evaluate(() =>
    [...document.querySelectorAll("h1, h2, h3, p, button, label, strong")]
      .filter(
        (element) => {
          const style = getComputedStyle(element);
          return (
            !element.classList.contains("hub-visually-hidden") &&
            element.closest(".hub-visually-hidden") === null &&
            element.clientWidth > 0 &&
            element.clientHeight > 0 &&
            ((["hidden", "clip"].includes(style.overflowY) &&
              element.scrollHeight > element.clientHeight + 1) ||
              (["hidden", "clip"].includes(style.overflowX) &&
                style.textOverflow !== "ellipsis" &&
                element.scrollWidth > element.clientWidth + 1))
          );
        },
      )
      .map((element) => ({
        tag: element.tagName,
        className: element.className,
        text: element.textContent?.slice(0, 80),
        client: [element.clientWidth, element.clientHeight],
        scroll: [element.scrollWidth, element.scrollHeight],
      })),
  );
  assert.deepEqual(clipped, [], `${label}: visible text clipped`);
}

async function assertZoomLayout(page) {
  await page.evaluate(() => {
    document.documentElement.style.zoom = "2";
  });
  const result = await page.evaluate(() => ({
    documentWidth: document.documentElement.scrollWidth,
    clientWidth: document.documentElement.clientWidth,
    bodyWidth: document.body.scrollWidth,
  }));
  assert.ok(result.documentWidth <= result.clientWidth + 1, "200% zoom: document overflow");
  assert.ok(result.bodyWidth <= result.clientWidth + 1, "200% zoom: body overflow");
  await page.evaluate(() => {
    document.documentElement.style.zoom = "";
  });
}

async function captureCommandEvidence({ browser, url, artifacts }) {
  const context = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await context.addInitScript(installTauriMock, mockState());
  const page = await context.newPage();
  const focusTrace = [];
  await page.goto(url);
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor();
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  const peopleSearch = page.getByRole("searchbox", { name: "Search people" });
  await peopleSearch.focus();
  focusTrace.push(await page.evaluate(() => document.activeElement?.getAttribute("aria-label")));

  await page.keyboard.press("Control+K");
  const lens = page.getByRole("dialog", { name: "Command Lens" });
  await lens.waitFor();
  assert.equal(
    await page.locator(".command-lens").evaluate(
      (surface) => getComputedStyle(surface).opacity,
    ),
    "1",
    "Command Lens faded its backing surface",
  );
  const query = page.getByRole("combobox", { name: "Command Lens" });
  await query.waitFor();
  focusTrace.push(await page.evaluate(() => document.activeElement?.getAttribute("role")));
  assert.equal(await page.locator(".command-lens").count(), 1, "more than one Command Lens opened");
  assert.equal(await query.getAttribute("aria-expanded"), "true");

  await query.fill("nothing-local-matches");
  await page.getByText(/Nothing in your Yappers matches/).waitFor();
  await page.screenshot({ path: path.join(artifacts, "command-empty.png") });

  await query.fill("Ada");
  await page.getByRole("option").first().waitFor();
  const firstActive = await query.getAttribute("aria-activedescendant");
  assert.ok(firstActive, "Command Lens did not expose active descendant");
  await page.keyboard.press("ArrowDown");
  const secondActive = await query.getAttribute("aria-activedescendant");
  assert.notEqual(secondActive, firstActive, "ArrowDown did not move selection");
  await page.screenshot({ path: path.join(artifacts, "command-filtered.png") });

  await page.keyboard.press("Escape");
  await lens.waitFor({ state: "detached" });
  await assertFocused(page, peopleSearch, "Command Lens origin");
  focusTrace.push(await page.evaluate(() => document.activeElement?.getAttribute("aria-label")));

  await page.setViewportSize({ width: 390, height: 844 });
  await page.keyboard.press("Control+K");
  await page.getByRole("dialog", { name: "Command Lens" }).waitFor();
  await page.screenshot({
    path: path.join(artifacts, "command-compact.png"),
    fullPage: true,
  });
  await page.keyboard.press("Escape");
  await page
    .getByRole("dialog", { name: "Command Lens" })
    .waitFor({ state: "detached" });

  await page.setViewportSize({ width: 1280, height: 800 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.keyboard.press("Control+K");
  await page.getByRole("dialog", { name: "Command Lens" }).waitFor();
  assert.equal(
    await page.evaluate(
      () => getComputedStyle(document.documentElement).getPropertyValue("--hub-motion-utility").trim(),
    ),
    "0ms",
    "reduced motion did not disable utility motion",
  );
  await page.screenshot({
    path: path.join(artifacts, "command-reduced-motion.png"),
  });
  await page.keyboard.press("Escape");
  await page
    .getByRole("dialog", { name: "Command Lens" })
    .waitFor({ state: "detached" });
  await page.emulateMedia({ reducedMotion: "no-preference" });

  await page.keyboard.press("Control+K");
  const protectedQuery = page.getByRole("combobox", {
    name: "Command Lens",
  });
  await protectedQuery.fill("Add a person");
  const protectedOption = page
    .getByRole("option")
    .filter({ hasText: "Add a person" });
  await protectedOption.waitFor();
  await page.waitForFunction(
    (id) => document.getElementById(id)?.getAttribute("aria-selected") === "true",
    await protectedOption.getAttribute("id"),
  );
  await page.keyboard.press("Enter");
  const modal = page.getByRole("dialog", { name: "Add person" });
  await modal.waitFor();
  for (const selector of [".product-topbar", ".hub-dock", ".product-view"]) {
    assert.equal(
      await page.locator(selector).getAttribute("inert"),
      "",
      `${selector} was not inert while a blocking modal was open`,
    );
  }
  assert.equal(
    await page.evaluate(() => window.__HUB_TEST__.friendRequestCalls()),
    0,
    "Command Lens submitted protected Add Person action directly",
  );
  await page.keyboard.press("Control+K");
  assert.equal(
    await page.getByRole("dialog", { name: "Command Lens" }).count(),
    0,
    "blocking modal allowed Command Lens",
  );
  await page.screenshot({
    path: path.join(artifacts, "command-modal-blocked.png"),
  });
  const lockedModalSession = await page.evaluate(async () => {
    const { utilityStore } = await import(
      "/src/state/utility/utilityStore.ts"
    );
    const modal = utilityStore.getState().modal;
    if (modal.status !== "open") throw new Error("test modal missing");
    globalThis.__lockedEscapeObserved = {
      count: 0,
      defaultPrevented: false,
    };
    window.addEventListener(
      "keydown",
      (event) => {
        if (event.key !== "Escape") return;
        globalThis.__lockedEscapeObserved.count += 1;
        globalThis.__lockedEscapeObserved.defaultPrevented =
          event.defaultPrevented;
      },
      true,
    );
    const lock = utilityStore
      .getState()
      .setModalDismissBlocked(modal.sessionId, true);
    if (lock.status !== "updated") throw new Error("modal lock rejected");
    return modal.sessionId;
  });
  await page.keyboard.press("Escape");
  assert.equal(await modal.count(), 1, "locked Escape dismissed modal");
  assert.deepEqual(
    await page.evaluate(() => globalThis.__lockedEscapeObserved),
    { count: 1, defaultPrevented: true },
    "locked Escape was not centrally consumed",
  );
  await page.locator(".dialog-backdrop").dispatchEvent("mousedown");
  assert.equal(await modal.count(), 1, "locked backdrop dismissed modal");
  await modal.getByRole("button", { name: "Close" }).click();
  assert.equal(await modal.count(), 1, "locked close control dismissed modal");
  const unlockResult = await page.evaluate(async (sessionId) => {
    const { utilityStore } = await import(
      "/src/state/utility/utilityStore.ts"
    );
    return utilityStore
      .getState()
      .setModalDismissBlocked(sessionId, false);
  }, lockedModalSession);
  assert.deepEqual(
    unlockResult,
    { status: "updated", dismissBlocked: false },
    "exact modal session did not unlock",
  );
  await modal.getByRole("button", { name: "Close" }).click();
  await modal.waitFor({ state: "detached" });
  await writeFile(
    path.join(artifacts, "command-focus-trace.json"),
    `${JSON.stringify(
      {
        origin: "Search people",
        opened: "combobox",
        restored: "Search people",
        observed: focusTrace,
      },
      null,
      2,
    )}\n`,
  );
  await context.close();
}

async function captureOpenIntentEvidence({ browser, url, artifacts }) {
  const friendInvite = "hubfriend2:OpenIntent_123";
  const readyContext = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await readyContext.addInitScript(installTauriMock, mockState());
  const readyPage = await readyContext.newPage();
  await readyPage.goto(url);
  await readyPage.getByRole("heading", { name: "Home", exact: true }).waitFor();

  const addResult = await readyPage.evaluate(async ({ friendInvite }) => {
    const { parseOpenIntent } = await import(
      "/src/app/open-intents/parseOpenIntent.ts"
    );
    const { openIntentCoordinator } = await import(
      "/src/app/open-intents/OpenIntentCoordinator.ts"
    );
    const parsed = parseOpenIntent(
      `iroh-hub://people/add?invite=${friendInvite}`,
    );
    if (!parsed.ok) throw new Error(parsed.error);
    return openIntentCoordinator.accept(parsed.intent, 10_000);
  }, { friendInvite });
  assert.equal(addResult, "dispatched");
  await readyPage.getByRole("dialog", { name: "Add person" }).waitFor();
  const codeInput = readyPage.getByRole("textbox", { name: "Friend invite" });
  assert.equal(await codeInput.inputValue(), friendInvite);
  assert.equal(
    await readyPage.evaluate(() => window.__HUB_TEST__.friendRequestCalls()),
    0,
    "deep link submitted Add Person without explicit confirmation",
  );
  const storageWhileOpen = await readyPage.evaluate(() => ({
    local: JSON.stringify(
      Array.from({ length: localStorage.length }, (_, index) => [
        localStorage.key(index),
        localStorage.getItem(localStorage.key(index)),
      ]),
    ),
    session: JSON.stringify(
      Array.from({ length: sessionStorage.length }, (_, index) => [
        sessionStorage.key(index),
        sessionStorage.getItem(sessionStorage.key(index)),
      ]),
    ),
  }));
  assert.equal(storageWhileOpen.local.includes(friendInvite), false);
  assert.equal(storageWhileOpen.session.includes(friendInvite), false);

  await readyPage.keyboard.press("Escape");
  await readyPage.getByRole("dialog", { name: "Add person" }).waitFor({
    state: "detached",
  });
  assert.equal((await readyPage.locator("body").innerText()).includes(friendInvite), false);
  await readyPage.getByRole("button", { name: "Add person" }).click();
  const reopenedInput = readyPage.getByRole("textbox", { name: "Friend invite" });
  assert.equal(await reopenedInput.inputValue(), "", "friend-code prefill survived modal close");
  await readyPage.keyboard.press("Escape");

  const invalidResult = await readyPage.evaluate(async () => {
    const { parseOpenIntent } = await import(
      "/src/app/open-intents/parseOpenIntent.ts"
    );
    const { openIntentCoordinator } = await import(
      "/src/app/open-intents/OpenIntentCoordinator.ts"
    );
    const parsed = parseOpenIntent(
      "iroh-hub://messages/../../seed?token=private",
    );
    if (parsed.ok) throw new Error("hostile URL was accepted");
    openIntentCoordinator.reject(parsed.error);
    return parsed.error;
  });
  assert.ok(["invalid-path", "invalid-query"].includes(invalidResult));
  await readyPage
    .locator(".feedback-ribbon")
    .getByText(
      "This open request is invalid, unavailable, or not allowed in the current account state.",
      { exact: true },
    )
    .waitFor();
  assert.equal(
    await readyPage.locator("#feedback-host .feedback-ribbon[role]").count(),
    0,
    "visible open-intent feedback duplicated live-region semantics",
  );
  assert.equal(
    (await readyPage.locator("body").innerText()).includes("token=private"),
    false,
    "raw invalid URL reached trusted UI",
  );
  await readyPage.screenshot({
    path: path.join(artifacts, "open-intent-rejected.png"),
  });

  const removedResult = await readyPage.evaluate(async () => {
    const { openIntentCoordinator } = await import(
      "/src/app/open-intents/OpenIntentCoordinator.ts"
    );
    return openIntentCoordinator.accept(
      { kind: "open-person", accountId: "9".repeat(64) },
      20_000,
    );
  });
  assert.equal(removedResult, "rejected");
  assert.deepEqual(await productRouterState(readyPage), {
    pathname: "/people",
    accountId: "a".repeat(64),
  });
  await readyContext.close();

  const coldState = mockState();
  coldState.holdSnapshot = true;
  const coldContext = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await coldContext.addInitScript(installTauriMock, coldState);
  const coldPage = await coldContext.newPage();
  await coldPage.goto(url);
  await coldPage.getByText("Opening Yappers", { exact: true }).waitFor();
  assert.equal(
    await coldPage.evaluate(async () => {
      const { openIntentCoordinator } = await import(
        "/src/app/open-intents/OpenIntentCoordinator.ts"
      );
      return openIntentCoordinator.accept(
        { kind: "navigate", route: { kind: "devices" } },
        30_000,
      );
    }),
    "queued",
  );
  await coldPage.evaluate(() => window.__HUB_TEST__.releaseSnapshot());
  await coldPage.getByRole("heading", { name: "Devices", exact: true }).waitFor();
  await coldContext.close();

  const recoveryState = mockState();
  recoveryState.snapshot.account = {
    state: "recovery_required",
    accountId: recoveryState.snapshot.account.accountId,
    deviceId: recoveryState.snapshot.account.deviceId,
    deviceGeneration: recoveryState.snapshot.account.deviceGeneration,
    backupPending: false,
  };
  const recoveryContext = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 800 },
  });
  await recoveryContext.addInitScript(installTauriMock, recoveryState);
  const recoveryPage = await recoveryContext.newPage();
  await recoveryPage.goto(url);
  await recoveryPage
    .getByRole("heading", { name: "Account recovery required" })
    .waitFor();
  assert.equal(
    await recoveryPage.evaluate(async () => {
      const { openIntentCoordinator } = await import(
        "/src/app/open-intents/OpenIntentCoordinator.ts"
      );
      return openIntentCoordinator.accept(
        { kind: "navigate", route: { kind: "devices" } },
        40_000,
      );
    }),
    "rejected",
  );
  assert.equal(
    await recoveryPage.getByRole("heading", { name: "Devices", exact: true }).count(),
    0,
    "deep link bypassed recovery gate",
  );
  await recoveryContext.close();

  await writeFile(
    path.join(artifacts, "open-intent-trace.json"),
    `${JSON.stringify(
      {
        addFriendPrefill: "memory-only and cleared",
        explicitSubmitCalls: 0,
        invalidUrlTrustedEffect: false,
        removedTargetTrustedEffect: false,
        coldDispatch: "devices",
        recoveryBypass: false,
      },
      null,
      2,
    )}\n`,
  );
}

async function captureSnapshotCoordinatorEvidence({ browser, url, artifacts }) {
  const loadingState = mockState();
  loadingState.holdSnapshot = true;
  const loadingContext = await browser.newContext({ locale: "en-US", viewport: { width: 1280, height: 800 } });
  await loadingContext.addInitScript(installTauriMock, loadingState);
  const loadingPage = await loadingContext.newPage();
  await loadingPage.goto(url);
  await loadingPage.getByText("Opening Yappers", { exact: true }).waitFor();
  await loadingPage.screenshot({ path: path.join(artifacts, "shell-loading.png") });
  await loadingContext.close();

  const errorState = mockState();
  errorState.initialStartupErrorCode = "store_unavailable";
  errorState.holdStartupError = true;
  const errorContext = await browser.newContext({ locale: "en-US", viewport: { width: 1280, height: 800 } });
  await errorContext.addInitScript(installTauriMock, errorState);
  const errorPage = await errorContext.newPage();
  await errorPage.goto(url);
  await errorPage.getByRole("heading", { name: "Yappers could not be opened" }).waitFor({
    timeout: 5_000,
  }).catch(async () => {
    const diagnostic = await errorPage.evaluate(() => ({
      body: document.body.innerText,
      startupOrder: window.__HUB_TEST__.startupOrder(),
      snapshotFetches: window.__HUB_TEST__.snapshotFetches(),
    }));
    assert.fail(`startup error state missing: ${JSON.stringify(diagnostic)}`);
  });
  await errorPage.getByText("Diagnostic code: store_unavailable", { exact: true }).waitFor();
  await errorPage.screenshot({ path: path.join(artifacts, "shell-startup-error.png") });
  await errorPage.evaluate(() => window.__HUB_TEST__.allowStartup());
  await errorPage.getByRole("button", { name: "Retry" }).click();
  await errorPage.getByRole("heading", { name: "Home", exact: true }).waitFor();
  assertShellListeners(
    await errorPage.evaluate(() => window.__HUB_TEST__.listenerEventNames()),
    "home route after startup-error retry",
  );
  await errorContext.close();

  const recoveryState = mockState();
  recoveryState.snapshot.account = {
    state: "recovery_required",
    accountId: recoveryState.snapshot.account.accountId,
    deviceId: recoveryState.snapshot.account.deviceId,
    deviceGeneration: recoveryState.snapshot.account.deviceGeneration,
    backupPending: false,
  };
  const recoveryContext = await browser.newContext({ locale: "en-US", viewport: { width: 1280, height: 800 } });
  await recoveryContext.addInitScript(installTauriMock, recoveryState);
  const recoveryPage = await recoveryContext.newPage();
  await recoveryPage.goto(url);
  await recoveryPage.getByRole("heading", { name: "Account recovery required" }).waitFor();
  await recoveryPage.screenshot({ path: path.join(artifacts, "shell-recovery.png") });
  await recoveryContext.close();
}
