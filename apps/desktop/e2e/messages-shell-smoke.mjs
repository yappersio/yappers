import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdir, rm } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";
import { installTauriMock, mockState } from "./product-shell-mock.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const artifacts = path.join(repoRoot, "target", "desktop-messages-shell-smoke");
const vite = path.join(desktopDir, "node_modules", "vite", "bin", "vite.js");
const port = 1433;
const url = `http://127.0.0.1:${port}`;
const server = spawn(
  process.execPath,
  [vite, "--host", "127.0.0.1", "--port", String(port), "--strictPort"],
  { cwd: desktopDir, stdio: "ignore", windowsHide: true },
);
let browser = null;

try {
  await waitForServer();
  await rm(artifacts, { recursive: true, force: true });
  await mkdir(artifacts, { recursive: true });
  browser = await launchBrowser();
  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
    reducedMotion: "reduce",
  });
  const initialState = mockState();
  const acceptedContact = initialState.snapshot.account.contacts.find(
    (contact) => contact.state === "accepted",
  );
  initialState.snapshot.account.contacts.push({
    ...structuredClone(acceptedContact),
    accountId: "d".repeat(64),
    profile: {
      ...structuredClone(acceptedContact.profile),
      displayName: "Lin",
    },
  });
  await context.addInitScript(installTauriMock, initialState);
  const page = await context.newPage();
  const pageErrors = [];
  const externalRequests = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  page.on("request", (request) => {
    if (new URL(request.url()).origin !== url) {
      externalRequests.push(request.url());
    }
  });

  await page.goto(url);
  await page.getByRole("link", { name: "Messages", exact: true }).click();
  await page
    .getByRole("link", { name: "Open conversation with Ada", exact: true })
    .click();
  const heading = page.getByRole("heading", {
    name: "Conversation with Ada",
    exact: true,
  });
  await heading.waitFor();
  await page
    .getByText("Private message 12 from encrypted local history", {
      exact: true,
    })
    .waitFor();
  assert.equal(
    await heading.evaluate((element) => document.activeElement === element),
    true,
    "Classic route heading did not receive focus",
  );
  assert.equal(
    await page.getByText(/online|presence/iu).count(),
    0,
    "Classic conversation invented presence",
  );

  for (const [width, height, file] of [
    [1280, 800, "classic-1280.png"],
    [720, 800, "classic-720.png"],
    [390, 800, "classic-390.png"],
  ]) {
    await page.setViewportSize({ width, height });
    await assertLayout(page, width);
    await page.screenshot({
      path: path.join(artifacts, file),
      fullPage: width === 390,
    });
  }

  await exerciseCompactCanvas(page);

  assert.deepEqual(pageErrors, []);
  assert.deepEqual(externalRequests, []);
  await context.close();
  process.stdout.write(`Messages shell smoke passed; evidence: ${artifacts}\n`);
} finally {
  await browser?.close().catch(() => undefined);
  server.kill();
}

async function exerciseCompactCanvas(page) {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.getByRole("button", { name: "Create Canvas", exact: true }).click();
  await page.getByPlaceholder("Name this Canvas").fill("Compact planning");
  await page.getByRole("button", { name: "Create", exact: true }).click();
  await page
    .getByRole("heading", { name: "Compact planning", exact: true })
    .waitFor();

  await page.getByRole("button", { name: "Add panel", exact: true }).click();
  await page.locator(".canvas-empty-picker select").selectOption({
    label: "Ada",
  });
  await page.getByRole("button", { name: "Add panel", exact: true }).click();
  await page.getByRole("button", { name: "Focus Ada panel" }).waitFor();
  await page.getByLabel("Manage Canvas panels", { exact: true }).click();
  await page.getByRole("combobox").selectOption({ label: "Lin" });
  await page.getByRole("button", { name: "Split right", exact: true }).click();
  await page.getByRole("button", { name: "Focus Lin panel" }).waitFor();
  await page.waitForFunction(
    () =>
      document.querySelectorAll("[data-canvas-panel-container-id]").length === 2,
  );

  const desktopBaseline = await currentLayoutDocument(page);
  const canvasId = desktopBaseline.messages.lastDestination.canvasId;
  const canvasBaseline = structuredClone(
    desktopBaseline.messages.canvases[canvasId],
  );
  const route = `/messages/canvases/${canvasId}`;

  for (const width of [390, 639]) {
    const beforeResize = await currentLayoutDocument(page);
    await page.setViewportSize({ width, height: 800 });
    await page.getByLabel("Canvas panel", { exact: true }).waitFor();
    assert.equal(
      await currentRoute(page),
      route,
      `${width}px replaced the Canvas route`,
    );
    assert.equal(
      await page.locator("[data-canvas-panel-container-id]").count(),
      1,
      `${width}px did not render exactly one Canvas panel`,
    );
    const compactGeometry = await page.evaluate(() => {
      const viewport = document
        .querySelector(".canvas-viewport")
        ?.getBoundingClientRect();
      const panel = document
        .querySelector("[data-canvas-panel-container-id]")
        ?.getBoundingClientRect();
      return viewport && panel
        ? {
            inlineDelta:
              Math.abs(viewport.left - panel.left) +
              Math.abs(viewport.right - panel.right),
            blockDelta:
              Math.abs(viewport.top - panel.top) +
              Math.abs(viewport.bottom - panel.bottom),
          }
        : null;
    });
    assert.ok(compactGeometry, `${width}px compact panel geometry missing`);
    assert.ok(
      compactGeometry.inlineDelta <= 2 && compactGeometry.blockDelta <= 2,
      `${width}px compact panel did not fill workspace`,
    );
    assert.deepEqual(
      await page.getByLabel("Canvas panel", { exact: true }).locator("option").allTextContents(),
      ["Ada", "Lin"],
      `${width}px panel switcher lost tree leaf order`,
    );
    assert.deepEqual(
      await currentLayoutDocument(page),
      beforeResize,
      `${width}px viewport change wrote persisted layout`,
    );
  }

  const beforeFocus = await currentLayoutDocument(page);
  const compactSwitcher = page.getByLabel("Canvas panel", { exact: true });
  await compactSwitcher.focus();
  await page.keyboard.press("Home");
  await page.waitForFunction(
    async ({ expectedRevision, expectedCanvasId }) => {
      const { uiLayoutStore } = await import(
        "/src/state/layout/uiLayoutStore.ts"
      );
      const document = uiLayoutStore.getState().document;
      return (
        document?.layoutRevision === expectedRevision &&
        document.messages.canvases[expectedCanvasId]?.focusedPanelId ===
          Object.entries(
            document.messages.canvases[expectedCanvasId]?.panels ?? {},
          ).find(([, panel]) => panel.source.accountId === "b".repeat(64))?.[0]
      );
    },
    {
      expectedRevision: beforeFocus.layoutRevision + 1,
      expectedCanvasId: canvasId,
    },
  );
  const focusedCompact = await currentLayoutDocument(page);
  assert.deepEqual(
    focusedCompact.messages.canvases[canvasId].root,
    canvasBaseline.root,
    "compact panel selection rewrote Canvas tree or weights",
  );
  assert.deepEqual(
    focusedCompact.messages.canvases[canvasId].panels,
    canvasBaseline.panels,
    "compact panel selection rewrote Canvas panel ids",
  );

  await page.setViewportSize({ width: 640, height: 800 });
  await page.waitForFunction(
    () =>
      document.querySelectorAll("[data-canvas-panel-container-id]").length === 2,
  );
  assert.equal(
    await page.getByLabel("Canvas panel", { exact: true }).count(),
    0,
    "640px incorrectly used compact Canvas composition",
  );
  assert.equal(await currentRoute(page), route);
  assert.deepEqual(
    await currentLayoutDocument(page),
    focusedCompact,
    "compact-to-desktop transition wrote persisted layout",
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

async function currentRoute(page) {
  return page.evaluate(async () => {
    const { productRouter } = await import("/src/app/router/router.tsx");
    return productRouter.state.location.pathname;
  });
}

async function assertLayout(page, width) {
  const layout = await page.evaluate(() => ({
    viewport: innerWidth,
    documentWidth: document.documentElement.scrollWidth,
    composer: document
      .querySelector(".message-composer")
      ?.getBoundingClientRect()
      .toJSON(),
  }));
  assert.ok(
    layout.documentWidth <= layout.viewport + 1,
    `${width}px Classic layout overflowed horizontally`,
  );
  assert.ok(layout.composer, `${width}px Classic composer missing`);
  assert.ok(
    layout.composer.left >= -1 && layout.composer.right <= layout.viewport + 1,
    `${width}px Classic composer clipped`,
  );
}

async function waitForServer() {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (server.exitCode !== null) throw new Error("Messages shell Vite exited");
    try {
      if ((await fetch(url)).ok) return;
    } catch {
      // Server still starting.
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error("Messages shell Vite did not start");
}

async function launchBrowser() {
  const configured = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE;
  if (configured) return chromium.launch({ executablePath: configured });
  try {
    return await chromium.launch({ channel: "chrome" });
  } catch {
    return chromium.launch({ channel: "msedge" });
  }
}
