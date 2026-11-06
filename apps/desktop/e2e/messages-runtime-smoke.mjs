import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import {
  access,
  mkdir,
  mkdtemp,
  readFile,
  rm,
  writeFile,
} from "node:fs/promises";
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
const artifacts = path.join(
  repoRoot,
  "target",
  "desktop-messages-runtime-smoke",
);
const startupTimeoutMs = 60_000;
const workflowTimeoutMs = 180_000;
const receiptTimeoutMs = 240_000;
const messageBody = "Phase 05 offline mailbox message";
const contentType = "text/plain; charset=utf-8";
const tempRoot = await mkdtemp(path.join(os.tmpdir(), "hub-messages-runtime-"));
const mailboxDataDir = path.join(tempRoot, "mailbox-data");
const mailboxConfig = path.join(tempRoot, "mailbox-client.json");
const senderDataDir = path.join(tempRoot, "sender-data");
const receiverDataDir = path.join(tempRoot, "receiver-data");
const thirdDataDir = path.join(tempRoot, "third-data");
const running = new Set();
const trace = {
  dataDirectories: {
    sender: "explicit-sender",
    receiver: "explicit-receiver",
    third: "explicit-third",
    mailbox: "explicit-mailbox",
    distinct: true,
  },
  friendship: null,
  offlineSend: null,
  senderRestart: null,
  receiverDelivery: null,
  receipt: null,
  clear: null,
  redaction: null,
  friendIngress: {
    exactErrorsPreserved: true,
    observedErrors: [],
  },
  runtimeFailure: null,
};
let sender = null;
let receiver = null;
let third = null;
let failure = null;

assert.notEqual(path.resolve(senderDataDir), path.resolve(receiverDataDir));
assert.notEqual(path.resolve(senderDataDir), path.resolve(thirdDataDir));
assert.notEqual(path.resolve(receiverDataDir), path.resolve(thirdDataDir));
await assertRuntimeE2eExecutable(desktopExecutable);
await access(mailboxExecutable);
await rm(artifacts, { recursive: true, force: true });
await mkdir(artifacts, { recursive: true });

try {
  launchMailbox();
  await waitForMailboxConfig();

  receiver = await startApp(receiverDataDir, "receiver");
  const receiverAccount = await createReadyAccount(receiver.page, "Bob");
  await waitForNetworkReady(receiver.page, "receiver");
  const receiverInvite = await publishFriendInvite(receiver.page);

  third = await startApp(thirdDataDir, "third");
  const thirdAccount = await createReadyAccount(third.page, "Carol");
  await waitForNetworkReady(third.page, "third");
  const thirdInvite = await publishFriendInvite(third.page);

  sender = await startApp(senderDataDir, "sender");
  const senderAccount = await createReadyAccount(sender.page, "Alice");
  await waitForNetworkReady(sender.page, "sender");

  const request = await invoke(sender.page, "request_friend", {
    friendInvite: receiverInvite,
    displayName: "Alice",
  });
  assert.ok(request.requestId, "friend request omitted request id");
  assert.ok(request.deliveryId, "friend request omitted delivery id");
  assert.ok(request.packetId, "friend request omitted packet id");
  await waitForContact(
    receiver.page,
    senderAccount.accountId,
    "pending",
    "receiver did not ingest friend request",
  );
  const pending = await snapshot(receiver.page);
  const pendingContact = readyAccount(pending).contacts.find(
    (contact) => contact.accountId === senderAccount.accountId,
  );
  assert.equal(
    pendingContact?.requestId,
    request.requestId,
    "friend ingress changed exact request id",
  );
  const accepted = await invoke(receiver.page, "accept_contact", {
    requestId: request.requestId,
  });
  await waitForContact(
    receiver.page,
    senderAccount.accountId,
    "accepted",
    "receiver did not commit acceptance",
  );
  await waitForContact(
    sender.page,
    receiverAccount.accountId,
    "accepted",
    "sender did not ingest acceptance",
  );
  trace.friendship = {
    requestId: request.requestId,
    requestDeliveryId: request.deliveryId,
    requestPacketId: request.packetId,
    decisionDeliveryId: accepted.deliveryId,
    decisionPacketId: accepted.packetId,
    states: ["accepted", "accepted"],
  };

  const thirdRequest = await invoke(sender.page, "request_friend", {
    friendInvite: thirdInvite,
    displayName: "Alice",
  });
  await waitForContact(
    third.page,
    senderAccount.accountId,
    "pending",
    "third client did not ingest friend request",
  );
  await invoke(third.page, "accept_contact", {
    requestId: thirdRequest.requestId,
  });
  await waitForContact(
    third.page,
    senderAccount.accountId,
    "accepted",
    "third client did not commit acceptance",
  );
  await waitForContact(
    sender.page,
    thirdAccount.accountId,
    "accepted",
    "sender did not ingest third-client acceptance",
  );

  await stopApp(receiver, "receiver before offline send");
  receiver = null;

  await openConversation(sender.page, receiverAccount.accountId);
  const composer = sender.page.getByRole("textbox", {
    name: "Message draft",
    exact: true,
  });
  await composer.fill(messageBody);
  await sender.page
    .getByRole("button", { name: "Send", exact: true })
    .click();
  await sender.page.getByText(messageBody, { exact: true }).waitFor({
    timeout: receiptTimeoutMs,
  });
  await waitFor(
    async () => (await composer.inputValue()) === "",
    receiptTimeoutMs,
    "offline send did not settle",
  );
  const senderHistoryBeforeRestart = await conversation(
    sender.page,
    receiverAccount.accountId,
  );
  const outgoing = findMessage(
    senderHistoryBeforeRestart,
    messageBody,
    "outgoing",
  );
  const activityBeforeRestart = await messageActivity(
    sender.page,
    outgoing.deliveryId,
  );
  assert.ok(
    activityBeforeRestart !== null &&
      ["pending", "retrying"].includes(activityBeforeRestart.state),
    `offline send became delivered without receiver: ${JSON.stringify(activityBeforeRestart)}`,
  );
  const deliveryState = await deliveryStateFor(
    sender.page,
    outgoing.deliveryId,
  );
  assert.ok(
    deliveryState === "queued" || deliveryState === "pending",
    `offline UI did not show queued/pending: ${deliveryState}`,
  );
  assert.equal(
    await sender.page.locator('[data-delivery-state="verified"]').count(),
    0,
    "offline receiver produced verified UI",
  );
  trace.offlineSend = {
    deliveryId: outgoing.deliveryId,
    packetId: outgoing.packetId,
    archiveSeq: outgoing.archiveSeq,
    activityState: activityBeforeRestart.state,
    uiState: deliveryState,
    receiverRunning: false,
  };
  await sender.page.screenshot({
    path: path.join(artifacts, "sender-offline-queued.png"),
    fullPage: true,
  });

  await assertBodyRedacted(sender.page, messageBody, "sender before restart");
  await assertNoPageErrors(sender, "sender before restart");
  await stopApp(sender, "sender restart");
  sender = await startApp(senderDataDir, "sender-restarted");
  await waitForContact(
    sender.page,
    receiverAccount.accountId,
    "accepted",
    "sender restart lost accepted relationship",
  );
  await openConversation(sender.page, receiverAccount.accountId);
  await sender.page.getByText(messageBody, { exact: true }).waitFor();
  const senderHistoryAfterRestart = await conversation(
    sender.page,
    receiverAccount.accountId,
  );
  const restartedOutgoing = findMessage(
    senderHistoryAfterRestart,
    messageBody,
    "outgoing",
  );
  assert.equal(restartedOutgoing.deliveryId, outgoing.deliveryId);
  assert.equal(restartedOutgoing.packetId, outgoing.packetId);
  const activityAfterRestart = await messageActivity(
    sender.page,
    outgoing.deliveryId,
  );
  const restartUiState = await deliveryStateFor(
    sender.page,
    outgoing.deliveryId,
  );
  if (restartUiState !== null) {
    assert.ok(
      activityAfterRestart !== null,
      "restart UI invented delivery without Activity projection",
    );
  }
  assert.notEqual(
    restartUiState,
    "verified",
    "sender restart invented verified delivery while receiver remained offline",
  );
  trace.senderRestart = {
    deliveryIdStable: true,
    packetIdStable: true,
    bodyRetained: true,
    activityState: activityAfterRestart?.state ?? null,
    uiState: restartUiState,
  };
  await sender.page.screenshot({
    path: path.join(artifacts, "sender-restart-pending.png"),
    fullPage: true,
  });

  receiver = await startApp(receiverDataDir, "receiver-restarted");
  await waitForContact(
    receiver.page,
    senderAccount.accountId,
    "accepted",
    "receiver restart lost accepted relationship",
  );
  await waitForNetworkReady(receiver.page, "receiver restart");
  await waitFor(
    async () => {
      const page = await conversation(receiver.page, senderAccount.accountId);
      return page.messages.some((message) => message.text === messageBody);
    },
    receiptTimeoutMs,
    "receiver did not ingest mailbox message",
  );
  await openConversation(receiver.page, senderAccount.accountId);
  await receiver.page.getByText(messageBody, { exact: true }).waitFor();
  const receiverHistory = await conversation(
    receiver.page,
    senderAccount.accountId,
  );
  const incoming = findMessage(receiverHistory, messageBody, "incoming");
  await waitFor(
    async () => {
      const page = await conversation(receiver.page, senderAccount.accountId);
      return page.readThroughSeq === incoming.archiveSeq;
    },
    workflowTimeoutMs,
    "visible receiver message did not update device-local read-through",
  );
  trace.receiverDelivery = {
    deliveryId: incoming.deliveryId,
    packetId: incoming.packetId,
    archiveSeq: incoming.archiveSeq,
    readThroughSeq: incoming.archiveSeq,
  };
  await receiver.page.screenshot({
    path: path.join(artifacts, "receiver-received.png"),
    fullPage: true,
  });

  await waitFor(
    async () => {
      const item = await messageActivity(sender.page, outgoing.deliveryId);
      return item?.state === "received" || item?.state === "sent";
    },
    receiptTimeoutMs,
    "sender did not observe verified receipt",
  );
  await reloadConversation(sender.page, receiverAccount.accountId);
  await waitFor(
    async () =>
      (await deliveryStateFor(sender.page, outgoing.deliveryId)) ===
      "verified",
    workflowTimeoutMs,
    "sender UI did not project verified receipt",
  );
  const verifiedActivity = await messageActivity(
    sender.page,
    outgoing.deliveryId,
  );
  trace.receipt = {
    deliveryId: outgoing.deliveryId,
    packetId: outgoing.packetId,
    activityState: verifiedActivity.state,
    uiState: "verified",
  };
  await sender.page.screenshot({
    path: path.join(artifacts, "sender-receipt-verified.png"),
    fullPage: true,
  });

  await assertBodyRedacted(sender.page, messageBody, "sender after receipt");
  await assertBodyRedacted(receiver.page, messageBody, "receiver after receipt");
  trace.redaction = {
    appSnapshots: true,
    activityPayloads: true,
  };

  await receiver.page
    .locator('[data-focus-origin="conversation-profile-trigger"]')
    .click();
  await receiver.page
    .getByRole("button", {
      name: "Clear history on this device",
      exact: true,
    })
    .click();
  await receiver.page
    .getByRole("button", { name: "Clear this device", exact: true })
    .click();
  await receiver.page
    .getByText("No messages in this device's history.", { exact: true })
    .waitFor();
  const clearedReceiver = await conversation(
    receiver.page,
    senderAccount.accountId,
  );
  const retainedSender = await conversation(
    sender.page,
    receiverAccount.accountId,
  );
  assert.deepEqual(clearedReceiver.messages, []);
  assert.equal(clearedReceiver.readThroughSeq, null);
  findMessage(retainedSender, messageBody, "outgoing");
  trace.clear = {
    receiverMessages: 0,
    receiverReadThroughSeq: null,
    senderRetained: true,
  };
  await receiver.page.screenshot({
    path: path.join(artifacts, "receiver-cleared.png"),
    fullPage: true,
  });
  await sender.page.screenshot({
    path: path.join(artifacts, "sender-retained.png"),
    fullPage: true,
  });

  await assertNoPageErrors(sender, "sender final");
  await assertNoPageErrors(receiver, "receiver final");
  await assertNoPageErrors(third, "third final");
  await writeTrace();
  process.stdout.write(`Messages runtime smoke passed; evidence: ${artifacts}\n`);
} catch (error) {
  failure = error;
  trace.runtimeFailure = exactError(error);
  recordBackendError(error);
  await writeTrace().catch(() => undefined);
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
  await invoke(page, "update_profile", {
    displayName,
    about: "",
    status: "",
  });
  await waitFor(
    async () =>
      readyAccount(await snapshot(page)).profile?.displayName === displayName,
    workflowTimeoutMs,
    `${displayName} profile did not commit`,
  );
  return readyAccount(await snapshot(page));
}

async function publishFriendInvite(page) {
  let account = readyAccount(await snapshot(page));
  if (account.friendInvite !== null) return account.friendInvite;
  await invoke(page, "prepare_friend_invite");
  await waitFor(async () => {
    account = readyAccount(await snapshot(page));
    return account.friendInvite !== null;
  }, workflowTimeoutMs, "friend invite did not prepare");
  return account.friendInvite;
}

async function openConversation(page, peerAccountId) {
  const conversationRoot = page.locator(
    `.messages-conversation[data-peer-account-id="${peerAccountId}"]`,
  );
  const root = await page.evaluate(() => new URL("/", location.href).href);
  await page.goto(root);
  await page
    .getByRole("link", { name: "Messages", exact: true })
    .click();
  await page
    .getByRole("tab", { name: "Classic", exact: true })
    .click();
  await page
    .locator(`a[href="/messages/classic/${peerAccountId}"]`)
    .first()
    .click({ timeout: startupTimeoutMs });
  await conversationRoot.waitFor({
    timeout: startupTimeoutMs,
  });
}

async function reloadConversation(page, peerAccountId) {
  await openConversation(page, peerAccountId);
}

async function waitForContact(page, accountId, state, message) {
  await waitFor(async () => {
    const account = readyAccount(await snapshot(page));
    return (
      account.contacts.find((contact) => contact.accountId === accountId)
        ?.state === state
    );
  }, workflowTimeoutMs, message);
}

async function waitForNetworkReady(page, label) {
  await waitFor(
    async () => (await snapshot(page)).backend.network.state === "ready",
    workflowTimeoutMs,
    `${label} network did not become ready`,
  );
}

async function conversation(page, peerAccountId) {
  return invoke(page, "get_conversation_page", {
    peerAccountId,
    beforeSeq: null,
  });
}

async function messageActivity(page, deliveryId) {
  const activity = await invoke(page, "get_recent_activity");
  return (
    activity.items.find(
      (item) =>
        item.deliveryId === deliveryId &&
        item.packetKind === "generic",
    ) ?? null
  );
}

async function deliveryStateFor(page, deliveryId) {
  const indicator = page.locator(
    `[data-delivery-id="${deliveryId}"] .message-delivery`,
  );
  if ((await indicator.count()) === 0) return null;
  return indicator.getAttribute("data-delivery-state");
}

function findMessage(page, text, direction) {
  const message = page.messages.find(
    (candidate) =>
      candidate.text === text && candidate.direction === direction,
  );
  assert.ok(message, `${direction} conversation body missing`);
  return message;
}

async function assertBodyRedacted(page, body, label) {
  const currentSnapshot = await snapshot(page);
  const activity = await invoke(page, "get_recent_activity");
  assert.equal(
    JSON.stringify(currentSnapshot).includes(body),
    false,
    `${label} AppSnapshot leaked message body`,
  );
  assert.equal(
    JSON.stringify(activity).includes(body),
    false,
    `${label} Activity leaked message body`,
  );
}

function readyAccount(current) {
  assert.equal(current.account.state, "ready", "account is not ready");
  return current.account;
}

async function snapshot(page) {
  return invoke(page, "get_app_snapshot");
}

async function invoke(page, command, args = {}) {
  try {
    return await page.evaluate(
      ({ command, args }) =>
        window.__TAURI_INTERNALS__.invoke(command, args),
      { command, args },
    );
  } catch (error) {
    const exact = exactError(error);
    recordBackendError(error);
    throw new Error(
      `${command} failed with exact backend error ${JSON.stringify(exact)}`,
      { cause: error },
    );
  }
}

function launchMailbox() {
  const child = spawn(
    mailboxExecutable,
    [
      "--local-only",
      "--data-dir",
      mailboxDataDir,
      "--health-bind",
      "127.0.0.1:0",
      "--write-client-config",
      mailboxConfig,
    ],
    { stdio: "ignore", windowsHide: true },
  );
  running.add(child);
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

async function startApp(dataDir, label) {
  const port = reservePortSync();
  const env = { ...process.env };
  delete env.HUB_NETWORK_DISABLED;
  Object.assign(env, {
    HUB_DATA_DIR: dataDir,
    HUB_DEFAULT_MAILBOX_CONFIG: mailboxConfig,
    HUB_NETWORK_LOCAL_ONLY: "1",
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port} --lang=en-US`,
    WEBVIEW2_USER_DATA_FOLDER: path.join(
      tempRoot,
      `webview-${dataDir === senderDataDir ? "sender" : label}`,
    ),
  });
  const child = spawn(desktopExecutable, [], {
    env,
    stdio: "ignore",
    windowsHide: true,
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
  assert.ok(context, `${label} did not expose WebView2 context`);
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

async function assertNoPageErrors(app, label) {
  await app.page.waitForTimeout(250);
  assert.deepEqual(app.pageErrors, [], `${label} emitted page error`);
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
  assert.equal(result.status, 0, "failed to reserve CDP port");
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
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      if (await predicate()) return;
      lastError = null;
    } catch (error) {
      lastError = exactError(error);
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(
    lastError === null
      ? message
      : `${message}; last exact error: ${JSON.stringify(lastError)}`,
  );
}

function exactError(error) {
  if (error && typeof error === "object") {
    return {
      name: error.name ?? null,
      message: error.message ?? String(error),
      code: error.code ?? error.cause?.code ?? null,
    };
  }
  return { name: null, message: String(error), code: null };
}

function recordBackendError(error) {
  const exact = exactError(error);
  if (exact.code !== null) {
    trace.friendIngress.observedErrors.push(exact);
  }
}

async function writeTrace() {
  await writeFile(
    path.join(artifacts, "messages-runtime-trace.json"),
    `${JSON.stringify(trace, null, 2)}\n`,
    "utf8",
  );
}
