import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdir, rm } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const artifacts = path.join(repoRoot, "target", "desktop-ui-shell-smoke");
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
  browser = await launchBrowser();
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  await context.addInitScript(installTauriMock, mockState());
  const page = await context.newPage();
  const pageErrors = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));

  await page.goto(url);
  await page.getByRole("heading", { name: "Friends", exact: true }).waitFor();
  assert.equal(await page.evaluate(() => window.__HUB_TEST__.activeListeners()), 1);
  await assertLayout(page, "desktop");
  await page.screenshot({ path: path.join(artifacts, "friends-1280.png") });

  await page.evaluate(() => {
    window.__HUB_TEST__.setProfile("New profile", 9);
    window.__HUB_TEST__.emitStateChanged(9);
  });
  await page.getByText("New profile", { exact: true }).waitFor();
  await page.evaluate(() => window.__HUB_TEST__.setProfile("Old profile", 8));
  const refreshButton = page.getByRole("button", { name: "Refresh status" });
  await refreshButton.click();
  await page.waitForFunction(() => !document.querySelector('[aria-label="Refresh status"]')?.hasAttribute("disabled"));
  assert.equal(await page.getByText("Old profile", { exact: true }).count(), 0);
  await page.getByText("New profile", { exact: true }).waitFor();

  await page.evaluate(() => window.__HUB_TEST__.failNext("get_app_snapshot"));
  await refreshButton.click();
  await page.getByRole("alert").filter({ hasText: "Status could not be refreshed." }).waitFor();
  await page.waitForFunction(() => !document.querySelector('[aria-label="Refresh status"]')?.hasAttribute("disabled"));
  await refreshButton.click();
  await page.getByText("Status could not be refreshed.", { exact: true }).waitFor({ state: "detached" });

  await page.getByRole("button", { name: "Devices", exact: true }).click();
  await page.getByRole("heading", { name: "Devices", exact: true }).waitFor();
  await assertLayout(page, "devices");
  await page.screenshot({ path: path.join(artifacts, "devices-1280.png") });

  await page.getByRole("button", { name: "Friends", exact: true }).click();
  const activityButton = page.getByRole("button", { name: "Network activity" });
  await activityButton.click();
  await page.getByRole("heading", { name: "Network activity" }).waitFor();
  await page.keyboard.press("Escape");
  await page.locator("#activity-sidebar").waitFor({ state: "detached" });
  await assertFocused(page, activityButton, "activity trigger");

  const settingsButton = page.getByRole("button", { name: "Content sharing settings" });
  await settingsButton.click();
  await page.getByRole("heading", { name: "Content sharing" }).waitFor();
  await page.keyboard.press("Escape");
  await page.locator("#content-settings-sidebar").waitFor({ state: "detached" });
  await assertFocused(page, settingsButton, "settings trigger");

  const profileButton = page.getByRole("button", { name: "Edit profile" });
  await profileButton.click();
  await page.getByRole("dialog", { name: "Edit profile" }).waitFor();
  await page.keyboard.press("Escape");
  await page.getByRole("dialog", { name: "Edit profile" }).waitFor({ state: "detached" });
  await assertFocused(page, profileButton, "profile trigger");

  await page.setViewportSize({ width: 720, height: 520 });
  await assertLayout(page, "compact");
  await page.screenshot({ path: path.join(artifacts, "friends-720.png") });

  await page.setViewportSize({ width: 560, height: 700 });
  await assertLayout(page, "collapsed");
  await page.screenshot({ path: path.join(artifacts, "friends-560.png"), fullPage: true });

  await page.setViewportSize({ width: 390, height: 844 });
  await assertLayout(page, "mobile");
  await page.screenshot({ path: path.join(artifacts, "friends-390.png"), fullPage: true });

  assert.deepEqual(pageErrors, [], `page errors: ${pageErrors.join(" | ")}`);
  await context.close();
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

async function assertLayout(page, label) {
  const result = await page.evaluate(() => {
    const sidebar = document.querySelector(".product-sidebar")?.getBoundingClientRect();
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
    assert.ok(result.sidebar.bottom <= result.view.top + 1, `${label}: sidebar overlaps mobile view`);
  }
}

async function assertFocused(page, locator, label) {
  await page.waitForFunction(
    (element) => document.activeElement === element,
    await locator.elementHandle(),
    { timeout: 1_000 },
  ).catch(() => assert.fail(`${label} did not regain focus`));
}

function installTauriMock(initial) {
  const callbacks = {};
  let nextCallback = 1;
  let nextEvent = 1;
  const listeners = new Map();
  let failCommand = null;
  let snapshot = structuredClone(initial.snapshot);
  let settings = structuredClone(initial.settings);
  window.__TAURI_INTERNALS__ = {
    callbacks,
    transformCallback(callback, once = false) {
      const id = nextCallback++;
      callbacks[id] = (payload) => {
        callback?.(payload);
        if (once) delete callbacks[id];
      };
      return id;
    },
    unregisterCallback(id) {
      delete callbacks[id];
    },
    async invoke(command, args = {}) {
      if (failCommand === command) {
        failCommand = null;
        throw { code: "mock_command_failed" };
      }
      switch (command) {
        case "plugin:event|listen": {
          const eventId = nextEvent++;
          listeners.set(eventId, args.handler);
          return eventId;
        }
        case "plugin:event|unlisten":
          listeners.delete(args.eventId);
          return null;
        case "get_app_snapshot":
          return structuredClone(snapshot);
        case "get_recent_activity":
          return { revision: snapshot.revision, items: initial.activity, providerItems: [] };
        case "get_activity_page":
          return { revision: snapshot.revision, items: initial.activity, nextCursor: null };
        case "get_content_resource_settings":
          return structuredClone(settings);
        case "update_content_resource_settings":
          settings = { ...settings, ...args.settings, revision: settings.revision + 1 };
          return structuredClone(settings);
        case "update_profile":
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: {
              ...snapshot.account,
              profile: {
                displayName: args.displayName,
                about: args.about || null,
                status: args.status || null,
                hasAvatar: false,
                revision: snapshot.account.profile.revision + 1,
              },
            },
          };
          return structuredClone(snapshot);
        default:
          throw { code: `unexpected_mock_command:${command}` };
      }
    },
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener(_event, eventId) {
      listeners.delete(eventId);
    },
  };
  window.__HUB_TEST__ = {
    activeListeners() {
      return listeners.size;
    },
    emitStateChanged(revision) {
      for (const [eventId, callbackId] of listeners) {
        callbacks[callbackId]?.({
          event: "app-state-changed",
          id: eventId,
          payload: { revision },
        });
      }
    },
    failNext(command) {
      failCommand = command;
    },
    setProfile(displayName, revision) {
      snapshot = {
        ...snapshot,
        revision,
        account: {
          ...snapshot.account,
          profile: { ...snapshot.account.profile, displayName, revision },
        },
      };
    },
  };
}

function mockState() {
  const accountA = "a".repeat(64);
  const accountB = "b".repeat(64);
  return {
    snapshot: {
      revision: 7,
      backend: {
        storeOpen: true,
        schemaVersion: 20,
        supportedSchemaVersion: 20,
        prereleaseDataArchived: false,
        contentStorageDegraded: false,
        network: { state: "ready" },
      },
      account: {
        state: "ready",
        accountId: accountA,
        deviceId: "d".repeat(64),
        deviceGeneration: 1,
        profile: {
          displayName: "Deniz",
          about: "P2P builder",
          status: "Online",
          hasAvatar: false,
          revision: 2,
        },
        friendCode: "hub1-friend-code-demo",
        contacts: [
          {
            accountId: accountB,
            state: "accepted",
            requestId: null,
            profile: {
              displayName: "Ada",
              about: "Distributed systems",
              status: "Ready",
              hasAvatar: false,
              revision: 3,
            },
          },
          {
            accountId: "c".repeat(64),
            state: "pending",
            requestId: "request-1",
            profile: {
              displayName: "Mert",
              about: null,
              status: null,
              hasAvatar: false,
              revision: 1,
            },
          },
        ],
        devices: {
          manifestId: "manifest-1",
          items: [
            {
              deviceId: "d".repeat(64),
              deviceGeneration: 1,
              status: "active",
              isLocal: true,
              irohEndpointId: "e".repeat(64),
            },
            {
              deviceId: "f".repeat(64),
              deviceGeneration: 2,
              status: "active",
              isLocal: false,
              irohEndpointId: "1".repeat(64),
            },
          ],
        },
        isAdmin: true,
        backupPending: false,
      },
    },
    activity: [
      {
        deliveryId: "delivery-1",
        packetId: "packet-1",
        localDeviceId: "d".repeat(64),
        localDeviceGeneration: 1,
        direction: "outgoing",
        peerAccountId: accountB,
        deliveryRevision: 1,
        packetKind: "generic",
        contentType: "text/plain; charset=utf-8",
        byteCount: 96,
        createdAtMs: Date.now(),
        state: "received",
        localDelivery: { attemptCount: 1, lastAttemptAtMs: Date.now(), nextRetryAtMs: null, terminalAtMs: Date.now() },
      },
    ],
    settings: {
      revision: 7,
      policyRevision: 1,
      enabled: true,
      paused: false,
      maxDiskBytes: 1_073_741_824,
      maxContentCount: 100,
      maxServeConcurrency: 4,
      maxUploadBytesPerSecond: 8_388_608,
      networkCondition: "allow_unknown",
      batteryCondition: "allow_unknown",
      retentionMs: 604_800_000,
      networkSignal: "allowed",
      batterySignal: "unknown",
      ciphertextBytes: 262_144,
      contentCount: 2,
      decision: "allowed",
    },
  };
}
