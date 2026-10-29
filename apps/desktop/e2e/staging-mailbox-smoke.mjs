import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { access, mkdir, mkdtemp, readFile, rename, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";
import {
  runtimeExecutable, assertRuntimeE2eExecutable, assertRuntimeE2ePayload,
} from "./runtime/runtime-feature.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const executable = process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repoRoot);
const mailboxConfigPath = requiredPath("HUB_STAGING_MAILBOX_CONFIG");
const evidencePath = requiredPath("HUB_STAGING_EVIDENCE");
const allowLocalMailbox = process.env.HUB_STAGING_ALLOW_LOCAL === "1";
const keepArtifacts = process.env.HUB_STAGING_KEEP === "1";
const explicitRoot = process.env.HUB_STAGING_SMOKE_ROOT;
const startupTimeoutMs = 45_000;
const operationTimeoutMs = 90_000;
const deliveryTimeoutMs = 150_000;

if (process.platform !== "win32") throw new Error("staging mailbox smoke requires Windows");
if (process.env.HUB_STAGING_INSTALLER_SHA256) {
  await assertRuntimeE2ePayload(executable, runtimeExecutable(repoRoot));
} else await assertRuntimeE2eExecutable(executable);
await access(mailboxConfigPath);

const mailboxConfigBytes = await readFile(mailboxConfigPath);
const mailboxConfig = JSON.parse(mailboxConfigBytes.toString("utf8"));
validateMailboxConfig(mailboxConfig, allowLocalMailbox);

const tempRoot = explicitRoot
  ? path.resolve(explicitRoot)
  : await mkdtemp(path.join(os.tmpdir(), "hub-staging-mailbox-"));
if (explicitRoot) assertSafeExplicitRoot(tempRoot);
await rm(tempRoot, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
await mkdir(tempRoot, { recursive: true });
await mkdir(path.dirname(evidencePath), { recursive: true });

const dataA = path.join(tempRoot, "account-a");
const dataB = path.join(tempRoot, "account-b");
const running = new Set();
const startedAt = new Date();
let appA = null;
let appB = null;
let completed = false;

try {
  appB = await startApp(dataB, "b-initial");
  const accountB = await createReadyAccount(appB, "Staging B");
  const codeB = await publishFriendCode(appB);
  await stopApp(appB, "B offline before friend request");
  appB = null;

  appA = await startApp(dataA, "a-initial");
  const accountA = await createReadyAccount(appA, "Staging A");
  await publishFriendCode(appA);

  const request = await invokeWithTimeout(
    appA,
    "request_friend",
    { friendCode: codeB, displayName: "Staging A" },
    "offline friend request",
  );
  assertMailboxSubmitted(request, "offline friend request");
  const requestBeforeRestart = await findActivity(appA, request.deliveryId);
  assertPendingOutbox(requestBeforeRestart, "friend request before restart");

  await stopApp(appA, "A restart with pending friend request");
  appA = await startApp(dataA, "a-request-restart");
  await waitNetworkReady(appA);
  const requestAfterRestart = await findActivity(appA, request.deliveryId);
  assertPendingOutbox(requestAfterRestart, "friend request after restart");

  appB = await startApp(dataB, "b-request-receive");
  await waitNetworkReady(appB);
  const pending = await waitForContact(appB, accountA.accountId, "pending");
  assert.ok(pending.requestId, "received friend request must carry request id");
  await invokeWithTimeout(
    appB,
    "accept_contact",
    { requestId: pending.requestId },
    "friend acceptance",
  );
  await waitForContact(appA, accountB.accountId, "accepted");
  await waitForContact(appB, accountA.accountId, "accepted");

  await stopApp(appB, "B offline before generic packet");
  appB = null;
  const payload = Array.from(Buffer.from("staging-offline-packet", "utf8"));
  const packet = await invokeWithTimeout(
    appA,
    "send_packet",
    {
      peerAccountId: accountB.accountId,
      contentType: "application/octet-stream",
      payload,
    },
    "offline generic packet",
  );
  assertMailboxSubmitted(packet, "offline generic packet");
  const packetBeforeRestart = await findActivity(appA, packet.deliveryId);
  assert.equal(packetBeforeRestart.packetId, packet.packetId);
  assert.equal(packetBeforeRestart.packetKind, "generic");
  assertPendingOutbox(packetBeforeRestart, "generic packet before restart");

  await stopApp(appA, "A restart with pending generic packet");
  appA = await startApp(dataA, "a-packet-restart");
  await waitNetworkReady(appA);
  const packetAfterRestart = await findActivity(appA, packet.deliveryId);
  assert.equal(packetAfterRestart.packetId, packet.packetId);
  assertPendingOutbox(packetAfterRestart, "generic packet after restart");

  await stopApp(appA, "A offline while B fetches generic packet");
  appA = null;

  appB = await startApp(dataB, "b-packet-receive");
  await waitNetworkReady(appB);
  const received = await waitForActivity(
    appB,
    (item) =>
      item.packetId === packet.packetId &&
      item.direction === "incoming" &&
      item.packetKind === "generic" &&
      item.state === "received",
    "B did not receive queued generic packet",
  );
  assert.equal(received.byteCount, packetAfterRestart.byteCount);

  appA = await startApp(dataA, "a-receipt-receive");
  await waitNetworkReady(appA);
  const delivered = await waitForActivity(
    appA,
    (item) =>
      item.deliveryId === packet.deliveryId &&
      item.packetId === packet.packetId &&
      item.direction === "outgoing" &&
      item.state === "received",
    "A outbox did not clear after recipient receipt",
  );
  assert.ok(delivered.localDelivery, "outgoing activity must retain delivery summary");
  assert.notEqual(
    delivered.localDelivery.terminalAtMs,
    null,
    "verified receipt must make delivery terminal",
  );
  assert.equal(delivered.localDelivery.nextRetryAtMs, null);

  const evidence = {
    schema: "hub.phase12.packaged-staging-mailbox-evidence",
    startedAtUtc: startedAt.toISOString(),
    completedAtUtc: new Date().toISOString(),
    host: {
      platform: process.platform,
      release: os.release(),
      arch: process.arch,
    },
    artifact: {
      executableSha256: await sha256File(executable),
      installerSha256: process.env.HUB_STAGING_INSTALLER_SHA256 ?? null,
      authenticodeStatus: process.env.HUB_STAGING_INSTALLER_SIGNATURE ?? null,
    },
    mailbox: {
      endpointId: mailboxConfig.endpoint_id,
      configSha256: sha256(mailboxConfigBytes),
      relayHints: mailboxConfig.relay_urls.length,
      directHints: mailboxConfig.direct_addresses.length,
      localRouteAllowed: allowLocalMailbox,
    },
    assertions: {
      friendRequestPath: request.deliveryPath,
      friendRequestPendingBeforeRestart: true,
      friendRequestPendingAfterRestart: true,
      bothContactsAccepted: true,
      genericPacketPath: packet.deliveryPath,
      genericPendingBeforeRestart: true,
      genericPendingAfterRestart: true,
      recipientReceivedPacket: true,
      senderVerifiedReceipt: true,
    },
    ids: {
      senderAccountId: accountA.accountId,
      recipientAccountId: accountB.accountId,
      packetId: packet.packetId,
      deliveryId: packet.deliveryId,
    },
  };
  await writeEvidence(evidencePath, evidence);
  completed = true;
  process.stdout.write(`packaged staging mailbox smoke passed; evidence: ${evidencePath}\n`);
} finally {
  if (appA !== null) await stopApp(appA, "A cleanup").catch(() => {});
  if (appB !== null) await stopApp(appB, "B cleanup").catch(() => {});
  for (const child of running) {
    if (child.exitCode === null && child.pid !== undefined) killTree(child.pid);
  }
  if (!keepArtifacts && (completed || explicitRoot === undefined)) {
    await rm(tempRoot, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
  }
}

async function createReadyAccount(app, displayName) {
  const created = await invokeWithTimeout(app, "create_account", {}, `${displayName} creation`);
  const words = created.backupWords.trim().split(/\s+/);
  assert.ok(words.length >= 12, "account creation must return a complete mnemonic");
  const verificationWords = created.verificationPositions.map(
    (position) => words[position],
  );
  assert.equal(verificationWords.length, 3);
  assert.ok(verificationWords.every((word) => typeof word === "string" && word.length > 0));
  const confirmed = await invokeWithTimeout(
    app,
    "confirm_account_backup",
    { verificationWords },
    `${displayName} backup confirmation`,
  );
  created.backupWords = "";
  verificationWords.fill("");
  words.fill("");
  assert.equal(confirmed.account.state, "ready");
  await waitNetworkReady(app);
  await invokeWithTimeout(
    app,
    "update_profile",
    { displayName, about: "", status: "" },
    `${displayName} profile`,
  );
  return invoke(app, "get_app_snapshot").then((snapshot) => snapshot.account);
}

async function publishFriendCode(app) {
  const snapshot = await invokeWithTimeout(app, "publish_friend_code", {}, "friend-code publish");
  assert.equal(snapshot.account.state, "ready");
  assert.match(snapshot.account.friendCode ?? "", /^hub1(?:-[0-9a-z]+)+$/);
  return snapshot.account.friendCode;
}

function assertMailboxSubmitted(response, label) {
  assert.equal(response.deliveryPath, "mailbox_submitted", `${label} must use durable mailbox`);
  assert.equal(response.receiptVerified, false, `${label} mailbox acceptance is not receipt`);
  assert.equal(response.outboxPending, true, `${label} must remain in sender outbox`);
}

function assertPendingOutbox(item, label) {
  assert.ok(["pending", "retrying"].includes(item.state), `${label} must remain retryable`);
  assert.ok(item.localDelivery, `${label} must have local outbox state`);
  assert.equal(item.localDelivery.terminalAtMs, null, `${label} must not be terminal`);
}

async function waitNetworkReady(app) {
  await waitFor(async () => {
    const snapshot = await invoke(app, "get_app_snapshot");
    if (snapshot.backend.network.state === "error") {
      throw new Error("desktop account network entered error state");
    }
    return snapshot.backend.network.state === "ready";
  }, operationTimeoutMs, "desktop account network did not become ready");
}

async function waitForContact(app, accountId, state) {
  let found = null;
  await waitFor(async () => {
    const snapshot = await invoke(app, "get_app_snapshot");
    if (snapshot.account.state !== "ready") return false;
    found = snapshot.account.contacts.find(
      (contact) => contact.accountId === accountId && contact.state === state,
    );
    return found !== undefined;
  }, deliveryTimeoutMs, `contact ${accountId} did not become ${state}`);
  return found;
}

async function findActivity(app, deliveryId) {
  const activity = await invoke(app, "get_recent_activity");
  const item = activity.items.find((candidate) => candidate.deliveryId === deliveryId);
  assert.ok(item, `activity missing delivery ${deliveryId}`);
  return item;
}

async function waitForActivity(app, predicate, message) {
  let found = null;
  await waitFor(async () => {
    const activity = await invoke(app, "get_recent_activity");
    found = activity.items.find(predicate) ?? null;
    return found !== null;
  }, deliveryTimeoutMs, message);
  return found;
}

async function startApp(dataDir, label) {
  const port = reservePortSync();
  const env = { ...process.env };
  env.HUB_DATA_DIR = dataDir;
  env.HUB_DEFAULT_MAILBOX_CONFIG = mailboxConfigPath;
  env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = `--remote-debugging-port=${port} --lang=en-US`;
  env.WEBVIEW2_USER_DATA_FOLDER = path.join(tempRoot, `webview-${label}`);
  const child = spawn(executable, [], { env, stdio: "ignore", windowsHide: false });
  running.add(child);
  const endpoint = `http://127.0.0.1:${port}`;
  await waitFor(async () => {
    if (child.exitCode !== null) throw new Error(`${label} exited before WebView2 initialized`);
    try {
      return (await fetch(`${endpoint}/json/version`)).ok;
    } catch {
      return false;
    }
  }, startupTimeoutMs, `${label} WebView2 CDP endpoint did not start`);
  const browser = await chromium.connectOverCDP(endpoint);
  const context = browser.contexts()[0];
  assert.ok(context, `${label} did not expose WebView2 context`);
  await waitFor(() => context.pages().length > 0, 5_000, `${label} did not expose page`);
  const page = context.pages()[0];
  await waitFor(
    async () =>
      page.url() !== "about:blank" &&
      page
        .evaluate(() => typeof window.__TAURI_INTERNALS__?.invoke === "function")
        .catch(() => false),
    startupTimeoutMs,
    `${label} Tauri page did not become ready`,
  );
  await page.waitForLoadState("domcontentloaded");
  await page.waitForTimeout(250);
  return { process: child, browser, page };
}

async function stopApp(app, label) {
  await app.browser.close().catch(() => {});
  if (app.process.exitCode === null) {
    assert.ok(app.process.pid !== undefined, `${label} process has no pid`);
    const result = spawnSync("taskkill.exe", ["/PID", String(app.process.pid), "/T", "/F"], {
      encoding: "utf8",
    });
    assert.equal(result.status, 0, `${label} taskkill failed`);
    await waitForExit(app.process, 5_000, `${label} did not exit`);
  }
  running.delete(app.process);
  await new Promise((resolve) => setTimeout(resolve, 500));
}

function invoke(app, command, args = {}) {
  return app.page.evaluate(
    ([name, payload]) => window.__TAURI_INTERNALS__.invoke(name, payload),
    [command, args],
  );
}

function invokeWithTimeout(app, command, args, label) {
  return withTimeout(invoke(app, command, args), operationTimeoutMs, `${label} timed out`);
}

function validateMailboxConfig(config, localAllowed) {
  assert.match(config.endpoint_id ?? "", /^[0-9a-f]{64}$/, "invalid mailbox endpoint id");
  assert.ok(Array.isArray(config.direct_addresses), "direct_addresses must be an array");
  assert.ok(Array.isArray(config.relay_urls), "relay_urls must be an array");
  assert.ok(
    config.direct_addresses.length + config.relay_urls.length > 0,
    "mailbox route has no address hints",
  );
  if (!localAllowed) {
    assert.ok(config.relay_urls.length > 0, "staging route must include public relay hints");
  }
}

function requiredPath(name) {
  const value = process.env[name];
  if (!value) throw new Error(`${name} is required`);
  return path.resolve(value);
}

function assertSafeExplicitRoot(candidate) {
  const parents = [path.join(repoRoot, "target"), os.tmpdir()].map((value) => path.resolve(value));
  const safe = parents.some((parent) => {
    const relative = path.relative(parent, candidate);
    return relative && relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative);
  });
  assert.ok(safe, "HUB_STAGING_SMOKE_ROOT must be a child of target or OS temp");
}

function reservePortSync() {
  const script = [
    "$listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)",
    "$listener.Start()",
    "$port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port",
    "$listener.Stop()",
    "Write-Output $port",
  ].join("; ");
  const result = spawnSync("powershell.exe", ["-NoProfile", "-Command", script], {
    encoding: "utf8",
  });
  assert.equal(result.status, 0, "failed to reserve CDP port");
  const port = Number.parseInt(result.stdout.trim(), 10);
  assert.ok(Number.isInteger(port) && port > 0);
  return port;
}

function killTree(pid) {
  spawnSync("taskkill.exe", ["/PID", String(pid), "/T", "/F"], { stdio: "ignore" });
}

async function waitForExit(child, timeoutMs, message) {
  if (child.exitCode !== null) return;
  await withTimeout(new Promise((resolve) => child.once("exit", resolve)), timeoutMs, message);
}

async function waitFor(predicate, timeoutMs, message) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(message);
}

function withTimeout(promise, timeoutMs, message) {
  let timer;
  return Promise.race([
    promise,
    new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error(message)), timeoutMs);
    }),
  ]).finally(() => clearTimeout(timer));
}

async function sha256File(file) {
  return sha256(await readFile(file));
}

function sha256(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

async function writeEvidence(file, evidence) {
  const temporary = `${file}.tmp-${process.pid}`;
  await writeFile(temporary, `${JSON.stringify(evidence, null, 2)}\n`, { flag: "wx" });
  await rename(temporary, file);
}
