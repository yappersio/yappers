// Real-client regression checks for the settings issues (#6 mailbox markup,
// #7 the lone storage Save). One off-screen client.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { readForegroundWindow } from "./runtime/foreground-state.mjs";
import { runtimeExecutable } from "./runtime/runtime-feature.mjs";
import {
  createRuntimeRoot,
  prepareRuntimeClients,
  launchDesktopClient,
  stopDesktopClient,
  removeRuntimeRoot,
  pollUntil,
} from "./runtime/harness.mjs";
import { createCheckLog } from "./runtime/regression-checks.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../..");
const executable = process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repository);
const log = createCheckLog("settings");
await log.flush();
const timeout = 60_000;
const apps = new Map();
let owner = null;
let exitCode = 0;

function wait(operation, message, timeoutMs = timeout) {
  return pollUntil(operation, { timeoutMs, intervalMs: 150, message });
}
function clean(value) {
  return String(value);
}
async function invoke(app, command, args = {}) {
  const result = await app.page.evaluate(
    async ({ command, args }) => {
      try {
        return { ok: true, value: await window.__TAURI_INTERNALS__.invoke(command, args) };
      } catch (error) {
        return { ok: false, error: JSON.parse(JSON.stringify(error)) };
      }
    },
    { command, args },
  );
  if (result.ok) return result.value;
  throw new Error(`${command}: ${JSON.stringify(result.error)}`);
}
const snapshot = (app) => invoke(app, "get_app_snapshot");
function assertBackground(label) {
  const sample = readForegroundWindow();
  const holder = [...apps.values()].find((app) => app.appPid === sample?.pid);
  if (holder) {
    writeFileSync(`${log.file}.abort`, `${label}: ${holder.label} took the owner's foreground\n`);
  }
  assert.ok(!holder, `${label}: ${holder?.label ?? "a client"} took the owner's foreground`);
}
async function start(client) {
  const app = await launchDesktopClient({ client, executable, chromium, background: true });
  apps.set(client.clientId, app);
  assertBackground(`${app.label} start`);
  await app.page.setViewportSize({ width: 1440, height: 900 });
  app.page.setDefaultTimeout(20_000);
  return app;
}
async function preferences(app) {
  await app.page.evaluate(() => {
    localStorage.setItem("hub.locale.v1", "en");
    localStorage.setItem(
      "yappers.onboarding.progress.v1",
      JSON.stringify({
        experience: true,
        privacy: true,
        mode: "spaces",
        permissions: true,
        savedAtMs: Date.now(),
      }),
    );
  });
}
async function createAccount(app, name) {
  await preferences(app);
  const result = await invoke(app, "create_account");
  const words = result.backupWords.trim().split(/\s+/u);
  result.backupWords = "";
  try {
    for (let attempt = 0; ; attempt += 1) {
      try {
        await invoke(app, "confirm_account_backup", {
          verificationWords: result.verificationPositions.map((index) => words[index]),
        });
        break;
      } catch (error) {
        if (attempt >= 20 || !String(error).includes("backup_not_pending")) throw error;
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
    }
  } finally {
    words.fill("");
  }
  await invoke(app, "update_profile", { displayName: name, about: "", status: "" });
  await app.page.reload();
  await wait(
    async () => (await snapshot(app)).backend.network.state === "ready",
    "network did not become ready",
  );
  await app.page.locator("[data-inbox-bell]").first().waitFor({ timeout });
}
async function settings(page, section) {
  await page.keyboard.press("Control+,");
  await page.locator('[data-scope="settings-route"]').waitFor();
  await page.locator(`a[href="/settings/${section}"]:visible`).first().click();
  await page.locator('[data-scope="settings-route"]').waitFor();
}
async function check(issue, step, operation) {
  try {
    const detail = await operation();
    await log.pass(issue, step, detail ?? "");
    assertBackground(`after ${issue} ${step}`);
    return true;
  } catch (error) {
    exitCode = 1;
    await log.fail(issue, step, clean(error?.stack ?? error));
    assertBackground(`after ${issue} ${step}`);
    return false;
  }
}

let app;
try {
  owner = await createRuntimeRoot("hub-regression-settings-");
  const clients = await prepareRuntimeClients(owner, ["a", "b", "c"]);
  app = await start(clients[0]);
  await createAccount(app, "Alice");

  await check("#6", "mailbox settings have no raw id", async () => {
    await settings(app.page, "mailbox");
    const body = await app.page.locator("body").innerText();
    assert.doesNotMatch(body, /settings-mailbox/u, "the raw section id is printed");
    const rows = app.page.locator('[data-scope="settings-page"][data-part="row"]');
    await wait(async () => (await rows.count()) >= 2, "mailbox status rows are missing");
    const text = await rows.allInnerTexts();
    if (!text.some((row) => /Setup/u.test(row))) {
      throw new Error(
        `the Setup row is missing; mailbox page says: ${(await app.page.locator('[data-scope="settings-route"]').innerText()).replace(/\s+/gu, " ").slice(0, 600)}`,
      );
    }
    if (!text.some((row) => /Offline delivery/u.test(row))) {
      throw new Error(
        `the Offline delivery row is missing; mailbox page says: ${(await app.page.locator('[data-scope="settings-route"]').innerText()).replace(/\s+/gu, " ").slice(0, 600)}`,
      );
    }
    return text.map((row) => row.replace(/\s+/gu, " ")).join(" | ");
  });

  await check("#7", "storage has no lone Save between sections", async () => {
    await settings(app.page, "contribution");
    const page = app.page.locator('[data-scope="settings-route"]');
    await page.waitFor();
    const saves = page.getByRole("button", { name: "Save", exact: true });
    assert.equal(await saves.count(), 0, "a Save button is shown before anything changed");
    const panel = page.locator(".settings-downloads");
    await panel.waitFor();
    return "no Save bar before a change; downloads panel present";
  });
} catch (error) {
  exitCode = 1;
  await log.fail("setup", "settings fixture", clean(error?.stack ?? error));
} finally {
  if (app) {
    try {
      await stopDesktopClient(app);
    } catch (error) {
      exitCode = 1;
      await log.fail("cleanup", "close client", clean(error?.stack ?? error));
    }
  }
  try {
    if (owner) await removeRuntimeRoot(owner);
  } catch (error) {
    exitCode = 1;
    await log.fail("cleanup", "remove runtime root", clean(error?.stack ?? error));
  }
  const summary = await log.finish();
  console.log(`Settings regression checks: ${summary.checks.length} recorded in ${summary.file}`);
  process.exitCode = exitCode;
}
