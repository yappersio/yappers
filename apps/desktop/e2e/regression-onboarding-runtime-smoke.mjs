// Real-client regression checks for the 0.0.1 onboarding issues (#99, #100) and
// the 0.0.2 checklist's "ready appears once" line. One fresh client, off-screen.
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
const log = createCheckLog("onboarding");
await log.flush();
const timeout = 90_000;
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
  app.page.setDefaultTimeout(20_000);
  return app;
}
async function ready(app) {
  await wait(
    async () => (await snapshot(app)).backend.network.state === "ready",
    "client network did not become ready",
  );
  await app.page.locator("[data-inbox-bell]").first().waitFor({ timeout });
  assertBackground(`${app.label} ready`);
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
  owner = await createRuntimeRoot("hub-regression-onboarding-");
  const clients = await prepareRuntimeClients(owner, ["a", "b", "c"]);
  app = await start(clients[0]);
  const card = (step) =>
    app.page.locator(`[data-scope="onboarding-card"][data-step="${step}"]:not([inert])`);
  const primary = (step) =>
    card(step).locator('[data-part="actions"] button[data-variant="primary"]');

  await check("#99", "scheme is Device, not the OS name", async () => {
    await card("experience").waitFor();
    const options = await app.page
      .locator('[data-part="scheme-group"] [data-scope="segmented"][data-part="item"]')
      .allInnerTexts();
    const text = options.join(" | ");
    assert.match(text, /Device/u, `scheme row says ${text}`);
    assert.doesNotMatch(text, /Windows/u, `scheme row still says ${text}`);
    return text;
  });

  await check("#100", "only the current step has a visible label", async () => {
    const steps = await app.page
      .locator('[data-scope="stepper"][data-part="step"]')
      .evaluateAll((nodes) =>
        nodes.map((node) => ({
          state: node.dataset.state,
          current: node.getAttribute("aria-current"),
          label: node.querySelector('[data-part="label"]')?.textContent ?? null,
        })),
      );
    assert.ok(steps.length >= 7, `stepper has ${steps.length} steps`);
    assert.equal(
      steps.filter((step) => step.state === "current").length,
      1,
      "stepper does not have exactly one current step",
    );
    const visibleLabels = steps.filter((step) => step.label !== null);
    assert.equal(visibleLabels.length, 1, `${visibleLabels.length} step labels are visible`);
    assert.equal(steps[0].state, "current", "the first step is not current");
    return `${steps.length} dots, current label "${visibleLabels[0].label}"`;
  });

  await check("checklist 1", "ready appears once", async () => {
    for (const step of ["experience", "connection-privacy"]) {
      await primary(step).click();
    }
    await card("account").locator('[data-scope="onboarding"][data-kind="create"] button').click();
    await card("password").locator('[data-part="actions"] button:not([type="submit"])').click();
    const wordNodes = card("backup").locator('[data-scope="onboarding"][data-part="word"]');
    await wordNodes.first().waitFor();
    const seedWords = await wordNodes.allTextContents();
    assert.ok(seedWords.length >= 12, "backend did not return the mnemonic");
    const backup = await invoke(app, "resume_account_backup");
    backup.backupWords = "";
    await primary("backup").click();
    const inputs = card("backup").locator('[data-part="verify-grid"] input');
    await inputs.first().waitFor();
    for (let index = 0; index < (await inputs.count()); index += 1) {
      await inputs.nth(index).fill(seedWords[backup.verificationPositions[index]]);
    }
    await primary("backup").click();
    seedWords.fill("");
    await card("profile").locator('input[autocomplete="name"]').fill("Onboarding");
    await primary("profile").click();
    await primary("ready").click();
    await app.page.getByRole("link", { name: "People", exact: true }).waitFor();
    const visibleCards = app.page.locator('[data-scope="onboarding-card"]:not([inert])');
    await wait(
      async () => (await visibleCards.count()) === 0,
      "the ready card stayed after entering the product",
      15_000,
    );
    await ready(app);
    await stopDesktopClient(app);
    apps.delete("a");
    app = await start(clients[0]);
    await ready(app);
    assert.equal(
      await app.page.locator('[data-scope="onboarding-card"]:not([inert])').count(),
      0,
      "the ready card came back after a restart",
    );
    assert.equal((await snapshot(app)).account.state, "ready", "account is not ready after restart");
    return "ready shown once, product and restart skip onboarding";
  });
} catch (error) {
  exitCode = 1;
  await log.fail("setup", "onboarding fixture", clean(error?.stack ?? error));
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
  console.log(`Onboarding regression checks: ${summary.checks.length} recorded in ${summary.file}`);
  process.exitCode = exitCode;
}
