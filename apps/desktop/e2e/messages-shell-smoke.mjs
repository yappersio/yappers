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
    locale: "en-US",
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

  await exerciseClassicAppearance(page);

  assert.deepEqual(pageErrors, []);
  assert.deepEqual(externalRequests, []);
  await context.close();
  process.stdout.write(`Messages shell smoke passed; evidence: ${artifacts}\n`);
} finally {
  await browser?.close().catch(() => undefined);
  server.kill();
}

async function exerciseClassicAppearance(page) {
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 800 });
    const trigger = page.getByRole("button", {
      name: "Customize Classic appearance",
      exact: true,
    });
    await trigger.click();
    await page
      .getByRole("heading", { name: "Messages appearance", exact: true })
      .waitFor();
    await page
      .getByRole("button", {
        name: "Close Messages appearance",
        exact: true,
      })
      .click();
    assert.equal(
      await trigger.evaluate((element) => document.activeElement === element),
      true,
      `${width}px Classic appearance did not restore exact opener focus`,
    );
  }
}

async function assertLayout(page, width) {
  const layout = await page.evaluate(() => ({
    viewport: innerWidth,
    documentWidth: document.documentElement.scrollWidth,
    composer: document
      .querySelector('[data-scope="composer"][data-part="root"]')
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
