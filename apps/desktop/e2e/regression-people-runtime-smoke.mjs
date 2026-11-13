// Real-client regression checks for the 0.0.1 people/friends issues (#2, #3, #4,
// #20, #52, #115, #117, #192, #200, #221) and the 0.0.2 checklist's friend-code
// lines. Every client runs off-screen through the shared harness; no product
// window is summoned and no owner data is touched.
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
const log = createCheckLog("people");
await log.flush();
const timeout = 60_000;
const apps = new Map();
const secrets = new Set();
let owner = null;
let exitCode = 0;

function wait(operation, message, timeoutMs = timeout) {
  return pollUntil(operation, { timeoutMs, intervalMs: 150, message });
}
function clean(value) {
  let text = String(value);
  for (const secret of secrets) if (secret) text = text.replaceAll(secret, "[redacted]");
  return text;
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
  const app = await launchDesktopClient({
    client,
    executable,
    chromium,
    background: true,
  });
  apps.set(client.clientId, app);
  assertBackground(`${app.label} start`);
  app.page.setDefaultTimeout(20_000);
  return app;
}
async function stop(app) {
  await stopDesktopClient(app);
}
async function preferences(app, locale = "en") {
  await app.page.evaluate((locale) => {
    localStorage.setItem("hub.locale.v1", locale);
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
  }, locale);
}
async function createAccount(app, name) {
  await preferences(app);
  const result = await invoke(app, "create_account");
  secrets.add(result.backupWords);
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
  await invoke(app, "update_profile", {
    displayName: name,
    about: "",
    status: "",
  });
  await app.page.reload();
  await ready(app);
  return (await snapshot(app)).account;
}
async function ready(app) {
  await wait(
    async () => (await snapshot(app)).backend.network.state === "ready",
    "client network did not become ready",
  );
  await app.page.locator("[data-inbox-bell]").first().waitFor({ timeout });
}
async function closeModal(app) {
  const close = app.page.locator('[data-scope="dialog"][data-part="close"]:visible').first();
  if ((await close.count()) > 0) await close.click();
  else await app.page.keyboard.press("Escape");
  await app.page
    .locator('[data-scope="dialog"][data-part="root"]')
    .first()
    .waitFor({ state: "hidden", timeout: 5_000 })
    .catch(() => undefined);
}
async function home(app) {
  await closeModal(app);
  await app.page.locator('a[href="/home"]:visible').first().click();
  await app.page.locator('a[href="/home"][aria-current="page"]').first().waitFor();
}
async function people(app) {
  await closeModal(app);
  await app.page.locator('a[href="/people"]:visible').first().click();
  await app.page.getByRole("heading", { name: "People", exact: true }).waitFor();
}
async function openDm(app, peerAccountId) {
  await closeModal(app);
  const root = await app.page.evaluate(() => new URL("/", location.href).href);
  await app.page.goto(root);
  await app.page.getByRole("link", { name: "Messages", exact: true }).click();
  await wait(
    async () => (await app.page.locator('[data-row="chat"]').count()) > 0,
    "the Messages list did not render a chat row",
  );
  const linked = app.page.locator(`a[href="/messages/classic/${peerAccountId}"]`).first();
  if ((await linked.count()) > 0) {
    await linked.click();
  } else {
    const row = app.page
      .locator('[data-row="chat"]')
      .filter({ hasText: "Bob" })
      .first();
    await row.waitFor();
    await row.click();
  }
  try {
    await app.page
      .locator('[data-scope="messages-header"][data-part="root"][data-view="classic"]')
      .waitFor({ timeout: 15_000 });
    await app.page
      .locator('[data-scope="messages-header"][data-part="title"]')
      .filter({ hasText: "Bob" })
      .waitFor({ timeout: 15_000 });
  } catch {
    const body = (await app.page.locator("body").innerText()).replace(/\s+/gu, " ");
    throw new Error(
      `DM did not open; url=${app.page.url()} body=${body.slice(0, 600)}`,
    );
  }
}
async function contact(app, accountId) {
  const current = await snapshot(app);
  return current.account.contacts.find((item) => item.accountId === accountId) ?? null;
}
async function prepareInvite(app) {
  if ((await snapshot(app)).account.friendInvite !== null) return;
  await invoke(app, "prepare_friend_invite");
  await wait(
    async () => (await snapshot(app)).account.friendInvite !== null,
    "the long friend invite was not prepared",
  );
}
async function check(issue, step, operation) {
  try {
    const detail = await operation();
    await log.pass(issue, step, detail === undefined ? "" : clean(detail));
    assertBackground(`after ${issue} ${step}`);
    return true;
  } catch (error) {
    exitCode = 1;
    await log.fail(issue, step, clean(error?.stack ?? error));
    assertBackground(`after ${issue} ${step}`);
    return false;
  }
}

let A;
let B;
let a;
let b;
let bShortCode = "";
let requestSentAt = 0;
let requestSent = false;
let toastTitle = "";
let toastSeenAt = 0;
let toastGoneAt = 0;
let maxFrameGapMs = 0;

try {
  owner = await createRuntimeRoot("hub-regression-people-");
  const clients = await prepareRuntimeClients(owner, ["a", "b", "c"]);
  A = await start(clients[0]);
  B = await start(clients[1]);
  a = await createAccount(A, "Alice");
  b = await createAccount(B, "Bob");
  await home(A);
  await home(B);
  await check("#115", "friend QR opens", async () => {
    await prepareInvite(A);
    await people(A);
    const trigger = A.page
      .locator('[data-scope="people-nav"][data-part="invite"]')
      .getByRole("button", { name: "Show QR code", exact: true });
    await trigger.waitFor();
    await trigger.click();
    const dialog = A.page.locator('[data-scope="dialog"][data-part="root"]').last();
    await dialog.waitFor();
    try {
      await dialog.locator('[data-scope="short-code"][data-part="qr-dialog"]').waitFor({
        timeout: 60_000,
      });
    } catch {
      throw new Error(`QR dialog did not appear; it shows: ${await dialog.innerText()}`);
    }
    const qrDialog = dialog.locator('[data-scope="short-code"][data-part="qr-dialog"]');
    const text = await qrDialog.innerText();
    assert.match(text, /YAPPERS:/u, "QR dialog does not show a YAPPERS: code");
    assert.equal(
      await qrDialog.locator('[role="alert"]').count(),
      0,
      "QR dialog shows an error",
    );
    const qr = qrDialog.locator('[role="img"]');
    assert.ok((await qr.count()) > 0, "QR frame is missing");
    await closeModal(A);
    await dialog.waitFor({ state: "hidden" });
    return "QR dialog rendered the YAPPERS: code and a QR frame";
  });

  bShortCode = (
    await wait(async () => {
      const value = await invoke(B, "friend_short_code");
      return value?.code ? value : null;
    }, "Bob did not publish a short code")
  ).code;
  secrets.add(bShortCode);
  const spacedLower = `${bShortCode.slice(0, 5).toLowerCase()} ${bShortCode.slice(6).toLowerCase()}`;

  await check("#2", "friend request by short code", async () => {
    await people(A);
    const add = A.page.getByRole("button", { name: "Add person", exact: true });
    await wait(() => add.isEnabled(), "Add person stayed disabled");
    await add.click();
    const dialog = A.page.getByRole("dialog", { name: "Add person", exact: true });
    await dialog.waitFor();
    const input = dialog.getByRole("textbox", { name: "Friend code or invite", exact: true });
    await input.fill(spacedLower);
    await dialog.getByRole("button", { name: "Find", exact: true }).click();
    const preview = dialog.locator('[data-scope="people-code-preview"][data-part="root"]');
    await preview.waitFor();
    assert.match(await preview.innerText(), /Bob/u, "preview did not name Bob");
    await A.page.evaluate(() => {
      window.__regressionTicks = [];
      window.__regressionTimer = setInterval(
        () => window.__regressionTicks.push(performance.now()),
        50,
      );
    });
    requestSentAt = Date.now();
    await A.page.getByRole("button", { name: "Send request", exact: true }).click();
    await wait(
      async () => (await contact(B, a.accountId))?.state === "pending",
      "Bob did not commit the incoming request",
    );
    requestSent = true;
    const ticks = await A.page.evaluate(() => {
      clearInterval(window.__regressionTimer);
      return window.__regressionTicks ?? [];
    });
    maxFrameGapMs = ticks.slice(1).reduce(
      (max, value, index) => Math.max(max, value - ticks[index]),
      0,
    );
    const body = await A.page.locator("body").innerText();
    assert.doesNotMatch(body, /bridge_validation_failed/u, "validation failure shown");
    assert.doesNotMatch(body, /Request queued|İstek sıraya alındı/u, "queued notice shown");
    await wait(
      async () => (await A.page.locator('[data-scope="toast"][data-part="root"]').count()) > 0,
      "no toast was shown for the request",
    );
    toastSeenAt = Date.now();
    toastTitle = await A.page
      .locator('[data-scope="toast"][data-part="title"]')
      .first()
      .innerText();
    return `toast=${toastTitle}, maxFrameGap=${Math.round(maxFrameGapMs)}ms`;
  });

  await check("#117", "adding a friend does not bring the ready card back", async () => {
    assert.ok(requestSent, "the friend request never went out");
    const onboarding = await A.page.locator('[data-scope="onboarding-card"]').count();
    assert.equal(onboarding, 0, "an onboarding/ready card is on screen");
    assert.equal(
      (await snapshot(A)).account.state,
      "ready",
      "account left the ready state",
    );
    assert.ok(maxFrameGapMs < 2_000, `the page stalled ${Math.round(maxFrameGapMs)}ms`);
    return `no onboarding card, max frame gap ${Math.round(maxFrameGapMs)}ms`;
  });

  await check("#52", "a normal request never says queued", async () => {
    assert.ok(requestSent, "the friend request never went out");
    assert.doesNotMatch(toastTitle, /queued/iu, `toast said ${toastTitle}`);
    const body = await A.page.locator("body").innerText();
    assert.doesNotMatch(body, /Request queued|İstek sıraya alındı/u, "queued notice shown");
    return `toast=${toastTitle}`;
  });

  await check("#20", "request toast closes after two seconds", async () => {
    // Identical-toast coalescing is unit-covered by toastQueue.test.ts ("collapses identical toasts into one").
    assert.ok(toastSeenAt > 0, "no request toast was observed");
    const started = Date.now();
    await wait(
      async () => (await A.page.locator('[data-scope="toast"][data-part="root"]').count()) === 0,
      "request toast did not close",
      8_000,
    );
    toastGoneAt = Date.now();
    const lifetime = toastGoneAt - toastSeenAt;
    assert.ok(lifetime <= 4_000, `toast lived ${lifetime}ms after it appeared`);
    return `${toastTitle} closed after ${lifetime}ms`;
  });

  await check("#200", "accepted friend keeps the request name", async () => {
    const pending = await contact(B, a.accountId);
    assert.ok(pending?.requestId, "Bob has no pending request to accept");
    await invoke(B, "accept_contact", { requestId: pending.requestId });
    await wait(
      async () => (await contact(B, a.accountId))?.state === "accepted",
      "Bob did not accept Alice",
    );
    await wait(
      async () => (await contact(A, b.accountId))?.state === "accepted",
      "Alice did not ingest the acceptance",
    );
    await people(B);
    const row = B.page.locator(
      `[data-scope="person-row"][data-contact-account-id="${a.accountId}"]`,
    );
    await wait(async () => (await row.count()) > 0, "accepted row missing");
    const first = await row.first().innerText();
    if (/Friend/u.test(first) && !/Alice/u.test(first)) {
      await wait(
        async () => /Alice/u.test(await row.first().innerText()),
        "row never got the request name",
        10_000,
      );
      throw new Error(`row showed a placeholder first: ${first}`);
    }
    assert.match(first, /Alice/u, `row did not keep the request name: ${first}`);
    return `first accepted row text: ${first.replace(/\s+/gu, " ").slice(0, 80)}`;
  });

  await check("#3", "busy friend shows online", async () => {
    await invoke(B, "update_profile", {
      displayName: "Bob",
      about: "",
      status: "Busy",
    });
    await openDm(A, b.accountId);
    const presence = await wait(async () => {
      const value = await invoke(A, "contact_presence");
      const row = value.people.find((person) => person.accountId === b.accountId);
      return row?.state === "online" ? row : null;
    }, "Alice never saw Bob online", 45_000);
    const subtitle = A.page.locator('[data-scope="messages-header"][data-part="subtitle"]');
    await wait(async () => {
      if ((await subtitle.count()) === 0) return false;
      return /Busy/u.test(await subtitle.first().innerText());
    }, "DM header did not show Busy", 20_000);
    const shown = await subtitle.first().innerText();
    assert.doesNotMatch(shown, /Offline/u, "DM header still says Offline");
    return `presence=${presence.state}, DM subtitle=${shown}`;
  });

  await check("#192", "DM header opens the profile", async () => {
    await openDm(A, b.accountId);
    const profile = A.page.locator('[data-scope="messages-profile"]').first();
    const before = {
      count: await profile.count(),
      visible: (await profile.count()) > 0 ? await profile.isVisible() : false,
    };
    await A.page
      .locator('[data-scope="messages-header"][data-part="person"]')
      .click();
    await A.page.waitForTimeout(1_200);
    const after = {
      count: await profile.count(),
      visible: (await profile.count()) > 0 ? await profile.isVisible() : false,
      toggle: await A.page
        .locator('[data-shell-part="context-toggle"]')
        .first()
        .getAttribute("aria-pressed")
        .catch(() => null),
    };
    if (!after.visible) {
      throw new Error(
        `profile not visible after header click; before=${JSON.stringify(before)} after=${JSON.stringify(after)} body=${(await A.page.locator("body").innerText()).replace(/\s+/gu, " ").slice(0, 300)}`,
      );
    }
    assert.match(await profile.innerText(), /Bob/u, "profile did not name Bob");
    await A.page.keyboard.press("Escape");
    await profile.waitFor({ state: "hidden" });
    return "header click opened Bob's profile";
  });

  await check("#221", "composer keeps focus when the panel closes", async () => {
    await openDm(A, b.accountId);
    const toggle = A.page.locator('[data-shell-part="context-toggle"]').first();
    assert.ok(
      (await toggle.count()) > 0,
      "the DM portal has no context toggle to open the profile panel",
    );
    if ((await toggle.getAttribute("aria-pressed")) !== "true") await toggle.click();
    await A.page.locator('[data-scope="messages-profile"]').first().waitFor();
    const composer = A.page.locator('[data-scope="composer"] textarea').last();
    await composer.click();
    await A.page.locator('[data-scope="messages-profile"]').first().waitFor({ state: "hidden" });
    const focused = await composer.evaluate((node) => node === document.activeElement);
    assert.ok(focused, "the composer lost focus when the panel closed");
    return "composer stayed focused";
  });

  await check("checklist 5", "change connection: old code stops, new code works", async () => {
    const before = await invoke(B, "permanent_friend_code");
    secrets.add(before.code);
    const rotated = await invoke(B, "rotate_permanent_friend_code");
    secrets.add(rotated.code);
    const oldLookup = await wait(async () => {
      try {
        await invoke(A, "resolve_short_code", { code: before.code });
        return null;
      } catch (error) {
        return error;
      }
    }, "the old permanent code still resolves", 5_000);
    assert.match(String(oldLookup), /not_found|code_not_found|unavailable/u);
    const fresh = await invoke(A, "resolve_short_code", { code: rotated.code });
    assert.ok(fresh?.accountId, "the new permanent code did not resolve");
    return `old code failed, new code resolved in ${fresh.accountId.slice(0, 8)}`;
  });

  await check("#4", "trusted friend with a later app password", async () => {
    await invoke(A, "app_password_set", {
      currentPassword: null,
      newPassword: "regression-pass-1",
    });
    await invoke(A, "set_backup_friends_enabled", { enabled: true });
    const status = await invoke(A, "set_backup_buddies", {
      accountId: a.accountId,
      peerAccountIds: [b.accountId],
      trusted: true,
      rootPassword: "regression-pass-1",
    });
    const buddy = status.buddies.find((item) => item.accountId === b.accountId);
    assert.ok(buddy?.trusted, "Bob is not listed as a trusted friend");
    return "set_backup_buddies accepted the post-creation password";
  });
} catch (error) {
  exitCode = 1;
  await log.fail("setup", "people fixture", clean(error?.stack ?? error));
} finally {
  for (const app of apps.values()) {
    try {
      await stop(app);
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
  console.log(`People regression checks: ${summary.checks.length} recorded in ${summary.file}`);
  process.exitCode = exitCode;
}
