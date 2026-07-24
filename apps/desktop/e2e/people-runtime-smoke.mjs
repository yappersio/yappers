import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { access, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const desktopExecutable =
  process.env.HUB_DESKTOP_EXE ??
  path.join(repoRoot, "target", "release", "hub-desktop.exe");
const mailboxExecutable =
  process.env.HUB_MAILBOX_EXE ??
  path.join(repoRoot, "target", "debug", "hub-mailbox.exe");
const vite = path.join(desktopDir, "node_modules", "vite", "bin", "vite.js");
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

await access(desktopExecutable);
await access(mailboxExecutable);
await mkdir(artifacts, { recursive: true });

try {
  if (isDebugDesktopExecutable()) {
    await access(vite);
    launchWebServer();
    await waitFor(async () => {
      try {
        return (await fetch("http://127.0.0.1:1420")).ok;
      } catch {
        return false;
      }
    }, startupTimeoutMs, "debug frontend server did not start");
  }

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
  let receiverCode = await publishFriendCode(receiver.page);

  const onlineOutcome = await sendFriendRequest(
    sender.page,
    receiverCode,
    ["direct_verified", "mailbox_submitted"],
  );
  receiverCode = "";
  await waitForContactState(
    receiver.page,
    senderAccount.accountId,
    "pending",
    "receiver did not commit the incoming request",
  );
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
  let receiverCode = await publishFriendCode(receiver.page);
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
    receiverCode,
    ["deferred", "degraded"],
    offlineOutcomeTimeoutMs,
  );
  receiverCode = "";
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
  await page.getByRole("heading", { name: "Your Hub account" }).waitFor();
  await page
    .getByRole("button", { name: "Create new account", exact: true })
    .click();
  await page
    .getByRole("heading", { name: "Back up your seed words", exact: true })
    .waitFor();
  const seedWords = await page.locator(".seed-grid li strong").allTextContents();
  assert.ok(seedWords.length >= 12, "backend did not return account mnemonic");
  await page.getByRole("button", { name: "I backed them up" }).click();
  const verificationFields = page.locator(".verify-grid label");
  for (let index = 0; index < (await verificationFields.count()); index += 1) {
    const field = verificationFields.nth(index);
    const label = await field.locator("span").innerText();
    const position = Number.parseInt(label.match(/\d+/u)?.[0] ?? "", 10);
    assert.ok(Number.isInteger(position) && position > 0);
    await field.locator("input").fill(seedWords[position - 1]);
  }
  await page
    .getByRole("button", { name: "Verify and continue", exact: true })
    .click();
  seedWords.fill("");
  await page
    .getByRole("heading", { name: "Set up your profile", exact: true })
    .waitFor();
  await page.getByRole("button", { name: "Skip for now", exact: true }).click();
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

async function publishFriendCode(page) {
  const existing = await snapshot(page);
  if (existing.account.state === "ready" && existing.account.friendCode !== null) {
    return existing.account.friendCode;
  }
  await page
    .getByRole("button", { name: "Publish friend code", exact: true })
    .click();
  let code = null;
  await waitFor(async () => {
    const current = await snapshot(page);
    if (current.account.state === "ready" && current.account.friendCode !== null) {
      code = current.account.friendCode;
      return true;
    }
    return false;
  }, workflowTimeoutMs, "friend code was not published");
  return code;
}

async function sendFriendRequest(
  page,
  friendCode,
  expectedOutcomes,
  timeoutMs = workflowTimeoutMs,
) {
  await page.getByRole("button", { name: "Add person", exact: true }).click();
  await page.getByRole("dialog", { name: "Add person", exact: true }).waitFor();
  await page
    .getByRole("textbox", { name: "Friend code", exact: true })
    .fill(friendCode);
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

function launchWebServer() {
  const child = spawn(
    process.execPath,
    [
      vite,
      "--host",
      "127.0.0.1",
      "--port",
      "1420",
      "--strictPort",
    ],
    { cwd: desktopDir, stdio: "ignore", windowsHide: true },
  );
  running.add(child);
}

function isDebugDesktopExecutable() {
  return desktopExecutable
    .toLowerCase()
    .includes(`${path.sep}debug${path.sep}`);
}

async function startApp(dataDir, label) {
  const port = reservePortSync();
  const env = { ...process.env };
  delete env.HUB_NETWORK_DISABLED;
  Object.assign(env, {
    HUB_DATA_DIR: dataDir,
    HUB_DEFAULT_MAILBOX_CONFIG: mailboxConfig,
    HUB_NETWORK_LOCAL_ONLY: "1",
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`,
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
