import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { access, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";
import { runtimeExecutable, assertRuntimeE2eExecutable } from "./runtime/runtime-feature.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const desktopExecutable =
  process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repoRoot);
const mailboxExecutable =
  process.env.HUB_MAILBOX_EXE ??
  path.join(repoRoot, "target", "release", "hub-mailbox.exe");
const artifacts = path.join(repoRoot, "target", "desktop-people-runtime-smoke");
const startupTimeoutMs = 60_000;
const workflowTimeoutMs = 90_000;
const offlineOutcomeTimeoutMs = 180_000;
const tempRoot = await mkdtemp(path.join(os.tmpdir(), "hub-people-runtime-"));
const mailboxDataDir = path.join(tempRoot, "mailbox-data");
const mailboxConfig = path.join(tempRoot, "mailbox-client.json");
const running = new Set();
const trace = {
  dataDirectoriesDistinct: true,
  online: {},
  offline: {},
};
let mailbox = null;
let failure = null;

await assertRuntimeE2eExecutable(desktopExecutable);
await access(mailboxExecutable);
await rm(artifacts, { recursive: true, force: true });
await mkdir(artifacts, { recursive: true });

try {
  mailbox = launchMailbox();
  await waitForMailboxConfig();
  await proveOnlineRequestAcceptRestart();
  await proveOfflineDeferredRestart();
  await writeFile(
    path.join(artifacts, "people-runtime-trace.json"),
    `${JSON.stringify(trace, null, 2)}\n`,
    "utf8",
  );
  process.stdout.write(`People runtime smoke passed; evidence: ${artifacts}\n`);
} catch (error) {
  failure = error;
  throw error;
} finally {
  for (const child of running) {
    if (child.exitCode === null && child.pid !== undefined) {
      killTree(child.pid);
    }
  }
  await new Promise((resolve) => setTimeout(resolve, 500));
  try {
    await rm(tempRoot, {
      recursive: true,
      force: true,
      maxRetries: 20,
      retryDelay: 100,
    });
  } catch (error) {
    if (failure === null) throw error;
  }
}

async function proveOnlineRequestAcceptRestart() {
  const senderDataDir = path.join(tempRoot, "online-sender-data");
  const receiverDataDir = path.join(tempRoot, "online-receiver-data");
  assertDistinct(senderDataDir, receiverDataDir);
  let sender = await startApp(senderDataDir, "online-sender");
  let receiver = await startApp(receiverDataDir, "online-receiver");
  const senderAccount = await createReadyAccount(sender.page, "Alice");
  const receiverAccount = await createReadyAccount(receiver.page, "Bob");
  await waitForNetworkReady(sender.page, "online sender");
  await waitForNetworkReady(receiver.page, "online receiver");
  let receiverInvite = await publishFriendInvite(receiver.page);

  const onlineOutcome = await sendFriendRequest(
    sender.page,
    receiverInvite,
    ["direct_verified", "mailbox_submitted"],
  );
  receiverInvite = "";
  await waitForContactState(
    receiver.page,
    senderAccount.accountId,
    "pending",
    "receiver did not commit the incoming request",
  );
  await receiver.page
    .getByRole("tab", { name: /^Pending\b/u })
    .click();
  await receiver.page.screenshot({
    path: path.join(artifacts, "pending-before-commit.png"),
  });
  const accept = receiver.page.getByRole("button", {
    name: "Accept Alice",
    exact: true,
  });
  await accept.waitFor();
  await accept.click();

  await waitForContactState(
    receiver.page,
    senderAccount.accountId,
    "accepted",
    "receiver did not commit local acceptance",
  );
  await waitForContactState(
    sender.page,
    receiverAccount.accountId,
    "accepted",
    "sender did not ingest the acceptance",
  );
  await sender.page.screenshot({
    path: path.join(artifacts, "accepted-after-commit-sender.png"),
  });
  await receiver.page.screenshot({
    path: path.join(artifacts, "accepted-after-commit-receiver.png"),
  });

  trace.online = {
    senderAccountId: senderAccount.accountId,
    receiverAccountId: receiverAccount.accountId,
    senderActivity: await friendActivity(sender.page),
    receiverActivity: await friendActivity(receiver.page),
    requestOutcome: onlineOutcome,
    statesBeforeRestart: ["accepted", "accepted"],
  };
  await assertNoPageErrors(sender, "online sender");
  await assertNoPageErrors(receiver, "online receiver");
  await stopApp(sender, "online sender");
  await stopApp(receiver, "online receiver");

  sender = await startApp(senderDataDir, "online-sender-restarted");
  receiver = await startApp(receiverDataDir, "online-receiver-restarted");
  await waitForContactState(
    sender.page,
    receiverAccount.accountId,
    "accepted",
    "sender restart lost accepted relationship",
  );
  await waitForContactState(
    receiver.page,
    senderAccount.accountId,
    "accepted",
    "receiver restart lost accepted relationship",
  );
  trace.online.statesAfterRestart = ["accepted", "accepted"];
  await sender.page.screenshot({
    path: path.join(artifacts, "accepted-restart-sender.png"),
  });
  await receiver.page.screenshot({
    path: path.join(artifacts, "accepted-restart-receiver.png"),
  });
  await stopApp(sender, "online sender restart");
  await stopApp(receiver, "online receiver restart");
}

async function proveOfflineDeferredRestart() {
  const senderDataDir = path.join(tempRoot, "offline-sender-data");
  const receiverDataDir = path.join(tempRoot, "offline-receiver-data");
  assertDistinct(senderDataDir, receiverDataDir);
  const receiver = await startApp(receiverDataDir, "offline-receiver");
  const receiverAccount = await createReadyAccount(receiver.page, "Dora");
  await waitForNetworkReady(receiver.page, "offline receiver");
  let receiverInvite = await publishFriendInvite(receiver.page);
  await receiver.page.screenshot({
    path: path.join(artifacts, "receiver-before-offline.png"),
  });
  await stopApp(receiver, "offline receiver");
  await stopMailbox();
  await rm(mailboxConfig, { force: true });
  mailbox = launchMailbox(true);
  await waitForMailboxConfig();

  let sender = await startApp(senderDataDir, "offline-sender");
  const senderAccount = await createReadyAccount(sender.page, "Cem");
  await waitForNetworkReady(sender.page, "offline sender");
  const requestOutcome = await sendFriendRequest(
    sender.page,
    receiverInvite,
    ["deferred", "degraded"],
    offlineOutcomeTimeoutMs,
  );
  receiverInvite = "";
  assert.equal(
    requestOutcome.deliveryPath,
    "deferred",
    "offline request did not reach the deferred delivery path",
  );
  assert.equal(
    requestOutcome.outboxPending,
    true,
    "offline deferred request did not retain durable outbox work",
  );
  const beforeRestart = await snapshot(sender.page);
  assert.equal(beforeRestart.account.state, "ready");
  assert.equal(
    contactState(beforeRestart, receiverAccount.accountId),
    "pending",
    "deferred sender did not retain canonical pending relationship",
  );
  const activityBeforeRestart = await friendActivity(sender.page);
  assert.ok(
    activityBeforeRestart.some(
      (item) =>
        item.packetKind === "friend_request" &&
        ["pending", "retrying", "sent"].includes(item.state),
    ),
    "deferred request did not retain durable activity",
  );
  await sender.page.screenshot({
    path: path.join(artifacts, "sender-offline-deferred.png"),
  });
  await stopApp(sender, "offline sender");

  sender = await startApp(senderDataDir, "offline-sender-restarted");
  await waitForContactState(
    sender.page,
    receiverAccount.accountId,
    "pending",
    "sender restart lost deferred pending relationship",
  );
  const activityAfterRestart = await friendActivity(sender.page);
  assert.ok(
    activityAfterRestart.some(
      (item) => item.packetKind === "friend_request",
    ),
    "sender restart lost durable friend request activity",
  );
  trace.offline = {
    senderAccountId: senderAccount.accountId,
    receiverAccountId: receiverAccount.accountId,
    outcome: requestOutcome,
    stateAfterRestart: "pending",
    activityBeforeRestart,
    activityAfterRestart,
  };
  await sender.page.screenshot({
    path: path.join(artifacts, "sender-deferred-restart.png"),
  });
  await assertNoPageErrors(sender, "offline sender restart");
  await stopApp(sender, "offline sender restart");
}

async function createReadyAccount(page, displayName) {
  // Current onboarding (the same anatomy spaces-runtime-smoke.mjs drives): experience and
  // privacy, create, skip the optional password, the backup words shown and three checked,
  // the profile, then ready.
  const card = (step) =>
    page.locator(`[data-scope="onboarding-card"][data-step="${step}"]:not([inert])`);
  const primary = (step) =>
    card(step).locator('[data-part="actions"] button[data-variant="primary"]');
  for (const step of ["experience", "connection-privacy"]) {
    await card(step).waitFor();
    await primary(step).click();
  }
  await card("account").locator('[data-scope="onboarding"][data-kind="create"] button').click();
  await card("password").locator('[data-part="actions"] button:not([type="submit"])').click();
  const wordNodes = card("backup").locator('[data-scope="onboarding"][data-part="word"]');
  await wordNodes.first().waitFor();
  const seedWords = await wordNodes.allTextContents();
  assert.ok(seedWords.length >= 12, "backend did not return account mnemonic");
  const backup = await page.evaluate(() =>
    window.__TAURI_INTERNALS__.invoke("resume_account_backup"),
  );
  backup.backupWords = "";
  await primary("backup").click();
  const inputs = card("backup").locator('[data-part="verify-grid"] input');
  await inputs.first().waitFor();
  for (let index = 0; index < (await inputs.count()); index += 1) {
    await inputs.nth(index).fill(seedWords[backup.verificationPositions[index]]);
  }
  await primary("backup").click();
  seedWords.fill("");
  // The display name is required: onboarding never ends without one.
  await card("profile").locator('input[autocomplete="name"]').fill(displayName);
  await primary("profile").click();
  await primary("ready").click();
  await page.getByRole("link", { name: "People", exact: true }).waitFor();
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor();
  await page.evaluate((name) =>
    window.__TAURI_INTERNALS__.invoke("update_profile", {
      displayName: name,
      about: "",
      status: "",
    }), displayName);
  let current = null;
  await waitFor(async () => {
    current = await snapshot(page);
    return (
      current.account.state === "ready" &&
      current.account.profile?.displayName === displayName
    );
  }, workflowTimeoutMs, `${displayName} profile did not commit`);
  assert.equal(current.account.state, "ready");
  assert.equal(current.account.profile?.displayName, displayName);
  await waitFor(
    async () =>
      !(await page
        .getByRole("button", { name: "Add person", exact: true })
        .isDisabled()),
    workflowTimeoutMs,
    `${displayName} profile did not reconcile into People`,
  );
  return current.account;
}

async function publishFriendInvite(page) {
  const existing = await snapshot(page);
  if (existing.account.state === "ready" && existing.account.friendInvite !== null) {
    return existing.account.friendInvite;
  }
  await page
    .getByRole("button", { name: "Retry friend invite", exact: true })
    .click();
  let invite = null;
  await waitFor(async () => {
    const current = await snapshot(page);
    if (current.account.state === "ready" && current.account.friendInvite !== null) {
      invite = current.account.friendInvite;
      return true;
    }
    return false;
  }, workflowTimeoutMs, "friend invite was not prepared");
  return invite;
}

async function sendFriendRequest(
  page,
  friendInvite,
  expectedOutcomes,
  timeoutMs = workflowTimeoutMs,
) {
  await page.getByRole("button", { name: "Add person", exact: true }).click();
  await page.getByRole("dialog", { name: "Add person", exact: true }).waitFor();
  await page
    .getByRole("textbox", { name: "Friend invite", exact: true })
    .fill(friendInvite);
  await page.getByRole("button", { name: "Send request", exact: true }).click();
  const selector = expectedOutcomes
    .map((outcome) => `[data-outcome="${outcome}"]`)
    .join(", ");
  const outcome = page.locator(selector);
  const failurePanel = page.locator(
    ".friend-request-outcome.degraded, .friend-dialog .form-error",
  );
  try {
    await waitFor(
      async () =>
        (await outcome.isVisible()) || (await failurePanel.first().isVisible()),
      timeoutMs,
      `request did not settle as ${expectedOutcomes.join("/")}`,
    );
    if (await outcome.isVisible()) {
      return {
        kind: await outcome.getAttribute("data-outcome"),
        deliveryPath: await outcome.getAttribute("data-delivery-path"),
        outboxPending:
          (await outcome.getAttribute("data-outbox-pending")) === "true",
      };
    }
    throw new Error("request settled as a typed failure");
  } catch (error) {
    await page.screenshot({
      path: path.join(
        artifacts,
        `request-${expectedOutcomes.join("-")}-timeout.png`,
      ),
    });
    const visibleState = await page
      .locator(".friend-request-outcome, .friend-dialog")
      .allInnerTexts();
    const requestSession = await page.evaluate(async () => {
      try {
        const module = await import(
          "/src/features/people/peopleSessionStore.ts"
        );
        return module.peopleSessionStore.getState().request;
      } catch {
        return null;
      }
    });
    throw new Error(
      `request did not settle as ${expectedOutcomes.join("/")}; request session: ${JSON.stringify(requestSession)}; visible state: ${JSON.stringify(visibleState)}; ${String(error)}`,
    );
  }
}

async function waitForNetworkReady(page, label) {
  await waitFor(async () => {
    const current = await snapshot(page);
    return current.backend.network.state === "ready";
  }, workflowTimeoutMs, `${label} network did not become ready`);
}

async function waitForContactState(page, accountId, state, message) {
  let lastError = null;
  try {
    await waitFor(async () => {
      try {
        const current = await snapshot(page);
        lastError = null;
        return contactState(current, accountId) === state;
      } catch (error) {
        lastError = String(error);
        return false;
      }
    }, workflowTimeoutMs, message);
  } catch {
    throw new Error(
      lastError === null ? message : `${message}; last snapshot error: ${lastError}`,
    );
  }
}

function contactState(current, accountId) {
  if (current.account.state !== "ready") return null;
  return (
    current.account.contacts.find(
      (contact) => contact.accountId === accountId,
    )?.state ?? null
  );
}

async function friendActivity(page) {
  const response = await page.evaluate(() =>
    window.__TAURI_INTERNALS__.invoke("get_recent_activity"),
  );
  return response.items
    .filter(
      (item) =>
        item.packetKind === "friend_request" ||
        item.packetKind === "friend_decision",
    )
    .map((item) => ({
      deliveryId: item.deliveryId,
      packetId: item.packetId,
      direction: item.direction,
      peerAccountId: item.peerAccountId,
      packetKind: item.packetKind,
      state: item.state,
    }));
}

function launchMailbox(drainOnly = false) {
  const args = [
    "--local-only",
    "--data-dir",
    mailboxDataDir,
    "--health-bind",
    "127.0.0.1:0",
    "--write-client-config",
    mailboxConfig,
  ];
  if (drainOnly) args.push("--drain-only");
  const child = spawn(
    mailboxExecutable,
    args,
    { stdio: "ignore", windowsHide: true },
  );
  running.add(child);
  return child;
}

async function waitForMailboxConfig() {
  await waitFor(async () => {
    try {
      const config = JSON.parse(await readFile(mailboxConfig, "utf8"));
      return config.direct_addresses.length > 0;
    } catch {
      return false;
    }
  }, startupTimeoutMs, "local mailbox client config was not created");
}

async function stopMailbox() {
  if (mailbox === null) return;
  await forceTerminateTree(mailbox, "offline mailbox");
  running.delete(mailbox);
  mailbox = null;
}

async function startApp(dataDir, label) {
  const port = reservePortSync();
  const env = { ...process.env };
  delete env.HUB_NETWORK_DISABLED;
  Object.assign(env, {
    HUB_DATA_DIR: dataDir,
    HUB_DEFAULT_MAILBOX_CONFIG: mailboxConfig,
    HUB_NETWORK_LOCAL_ONLY: "1",
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port} --lang=en-US`,
    WEBVIEW2_USER_DATA_FOLDER: path.join(tempRoot, `webview-${label}`),
  });
  const child = spawn(desktopExecutable, [], {
    env,
    stdio: "ignore",
    windowsHide: false,
  });
  running.add(child);
  const endpoint = `http://127.0.0.1:${port}`;
  await waitFor(async () => {
    if (child.exitCode !== null) {
      throw new Error(`${label} exited before WebView2 initialized`);
    }
    try {
      return (await fetch(`${endpoint}/json/version`)).ok;
    } catch {
      return false;
    }
  }, startupTimeoutMs, `${label} WebView2 CDP endpoint did not start`);
  const browser = await chromium.connectOverCDP(endpoint);
  const context = browser.contexts()[0];
  assert.ok(context, `${label} did not expose a WebView2 context`);
  await waitFor(
    () => context.pages().length > 0,
    5_000,
    `${label} did not expose a page`,
  );
  const page = context.pages()[0];
  const pageErrors = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  page.on("console", (message) => {
    if (message.type() !== "error") return;
    const location = message.location();
    if (
      message.text().includes("404 (Not Found)") &&
      location.url.endsWith("/favicon.ico")
    ) {
      return;
    }
    pageErrors.push(`console: ${message.text()}`);
  });
  await page.waitForLoadState("domcontentloaded");
  return { process: child, browser, page, pageErrors };
}

async function stopApp(app, label) {
  await app.browser.close().catch(() => undefined);
  await forceTerminateTree(app.process, label);
  running.delete(app.process);
}

async function snapshot(page) {
  return page.evaluate(async () => {
    try {
      return await window.__TAURI_INTERNALS__.invoke("get_app_snapshot");
    } catch (error) {
      throw new Error(`snapshot invoke failed: ${JSON.stringify(error)}`);
    }
  });
}

async function assertNoPageErrors(app, label) {
  await app.page.waitForTimeout(250);
  assert.deepEqual(app.pageErrors, [], `${label} runtime emitted a page error`);
}

function assertDistinct(first, second) {
  assert.notEqual(
    path.resolve(first),
    path.resolve(second),
    "People runtime clients must use distinct HUB_DATA_DIR values",
  );
}

function reservePortSync() {
  const script = [
    "$listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)",
    "$listener.Start()",
    "$port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port",
    "$listener.Stop()",
    "Write-Output $port",
  ].join("; ");
  const result = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-Command", script],
    { encoding: "utf8" },
  );
  assert.equal(result.status, 0, "failed to reserve a CDP port");
  const port = Number.parseInt(result.stdout.trim(), 10);
  assert.ok(Number.isInteger(port) && port > 0);
  return port;
}

function killTree(pid) {
  spawnSync("taskkill.exe", ["/PID", String(pid), "/T", "/F"], {
    stdio: "ignore",
  });
}

async function forceTerminateTree(child, label) {
  if (child.exitCode !== null) return;
  assert.ok(child.pid !== undefined, `${label} process has no pid`);
  killTree(child.pid);
  await waitFor(
    () => child.exitCode !== null,
    5_000,
    `${label} did not exit after taskkill`,
  );
}

async function waitFor(predicate, timeoutMs, message) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(message);
}
