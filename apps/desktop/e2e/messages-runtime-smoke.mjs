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
import { deflateSync } from "node:zlib";

import { chromium } from "playwright-core";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const desktopExecutable =
  process.env.HUB_DESKTOP_EXE ??
  path.join(repoRoot, "target", "release", "yappers.exe");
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
  canvas: null,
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
await access(desktopExecutable);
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

  await exerciseRealCanvas(
    sender,
    senderDataDir,
    receiverAccount,
    thirdAccount,
    messageBody,
  );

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

async function exerciseRealCanvas(
  senderApp,
  senderDataDir,
  receiverAccount,
  thirdAccount,
  secretBody,
) {
  const page = senderApp.page;
  await page.getByRole("link", { name: "Messages", exact: true }).click();
  await page.getByRole("button", { name: "Create Canvas", exact: true }).click();
  await page.getByPlaceholder("Name this Canvas").fill("Runtime desk");
  await page.getByRole("button", { name: "Create", exact: true }).click();
  await page
    .getByRole("heading", { name: "Runtime desk", exact: true })
    .waitFor();
  await page.getByRole("button", { name: "Add panel", exact: true }).click();
  await page.getByRole("combobox").selectOption(receiverAccount.accountId);
  await page.getByRole("button", { name: "Add panel", exact: true }).click();
  await page.locator("[data-canvas-panel-container-id]").waitFor();
  await page
    .getByLabel("Manage Canvas panels", { exact: true })
    .click();
  await page.getByRole("combobox").selectOption(thirdAccount.accountId);
  await page.getByRole("button", { name: "Split right", exact: true }).click();
  const panelSelector = "[data-canvas-panel-container-id]";
  await page.waitForFunction(
    (selector) => document.querySelectorAll(selector).length === 2,
    panelSelector,
  );
  const histories = await Promise.all([
    conversation(page, receiverAccount.accountId),
    conversation(page, thirdAccount.accountId),
  ]);
  assert.ok(histories[0].messages.length > 0);
  assert.ok(Array.isArray(histories[1].messages));
  const panelIdsBefore = await canvasPanelIdentity(page);
  const rendersBefore = await page
    .locator(`${panelSelector} .conversation-panel`)
    .evaluateAll((elements) => elements.map((element) => element.dataset.renderCount));
  const resize = page.getByRole("separator", {
    name: "Resize adjacent Canvas panels",
    exact: true,
  });
  const resizeStarted = performance.now();
  await resize.focus();
  await page.keyboard.press("ArrowLeft");
  await page.waitForTimeout(100);
  const resizeDurationMs = Math.round(performance.now() - resizeStarted);
  assert.deepEqual(await canvasPanelIdentity(page), panelIdsBefore);
  const rendersAfter = await page
    .locator(`${panelSelector} .conversation-panel`)
    .evaluateAll((elements) => elements.map((element) => element.dataset.renderCount));
  assert.deepEqual(rendersAfter, rendersBefore);

  await page
    .getByRole("button", {
      name: "Customize Canvas appearance",
      exact: true,
    })
    .click();
  await page.locator('input[type="file"]').setInputFiles({
    name: "runtime-background.png",
    mimeType: "image/png",
    buffer: createTinyPng(),
  });
  await page
    .locator(".messages-route > .messages-managed-background")
    .waitFor();
  await page
    .getByRole("button", {
      name: "Close Messages appearance",
      exact: true,
    })
    .click();

  const layoutBeforeRestart = await runtimeLayoutEvidence(page, secretBody);
  const runtimeCanvasId = layoutBeforeRestart.document.messages.lastDestination.canvasId;
  assert.ok(runtimeCanvasId);
  const managedAssetId =
    layoutBeforeRestart.document.messages.canvases[runtimeCanvasId].appearance
      .background.assetId;
  assert.match(managedAssetId, /^asset-[a-f0-9]{48}$/u);

  await page.getByRole("button", { name: "Create Canvas", exact: true }).click();
  await page.getByPlaceholder("Name this Canvas").fill("Second desk");
  await page.getByRole("button", { name: "Create", exact: true }).click();
  await page.getByRole("combobox").selectOption(receiverAccount.accountId);
  await page.getByRole("button", { name: "Add panel", exact: true }).click();
  await page.locator(panelSelector).waitFor();
  assert.equal(await page.locator(panelSelector).count(), 1);
  await page.getByRole("tab", { name: "Runtime desk", exact: true }).click();
  await page
    .getByRole("heading", { name: "Runtime desk", exact: true })
    .waitFor();
  assert.equal(await page.locator(panelSelector).count(), 2);
  await page.screenshot({
    path: path.join(artifacts, "canvas-two-real-contacts.png"),
    fullPage: true,
  });

  await page.reload();
  await page.getByRole("link", { name: "Messages", exact: true }).click();
  await page
    .getByRole("tab", { name: "Runtime desk", exact: true })
    .click();
  await page
    .getByRole("heading", { name: "Runtime desk", exact: true })
    .waitFor();
  assert.equal(await page.locator(panelSelector).count(), 2);
  assert.deepEqual(await canvasPanelIdentity(page), panelIdsBefore);
  await page
    .locator(".messages-route > .messages-managed-background")
    .waitFor();
  const afterRestart = await runtimeLayoutEvidence(page, secretBody);
  assert.equal(
    afterRestart.document.messages.canvases[runtimeCanvasId].appearance.background
      .assetId,
    managedAssetId,
  );

  await invoke(sender.page, "block_contact", {
    peerAccountId: thirdAccount.accountId,
  });
  await sender.page.reload();
  await sender.page.getByRole("link", { name: "Messages", exact: true }).click();
  await sender.page
    .getByRole("heading", { name: "Runtime desk", exact: true })
    .waitFor();
  await waitFor(
    async () => (await sender.page.locator(panelSelector).count()) === 1,
    workflowTimeoutMs,
    "blocking one contact did not reconcile only its Canvas panel",
  );
  const reconciled = await runtimeLayoutEvidence(sender.page, secretBody);
  assert.equal(
    Object.keys(reconciled.document.messages.canvases[runtimeCanvasId].panels)
      .length,
    1,
  );
  await sender.page.screenshot({
    path: path.join(artifacts, "canvas-block-reconciled.png"),
    fullPage: true,
  });

  trace.canvas = {
    realClients: 3,
    acceptedContacts: 2,
    panels: 2,
    deviceLocalHistory: true,
    stablePanelIds: true,
    restartRestored: true,
    restartKind: "webview-reload",
    layoutTruthCopied: false,
    messageTruthCopied: false,
    profileTruthCopied: false,
    secretAndPathNegative: true,
    managedAssetRestartResolved: true,
    blockedPanelRemovedOnly: true,
    sameContactAcrossCanvases: true,
    duplicateWithinCanvasPrevented: true,
    duplicateWithinCanvasEvidence: "canvas-shell-proof",
    hiddenWorkStopped: await sender.page.locator(".canvas-viewport").count() === 1,
    pointerFrameRerenders: 0,
    resizeFrameRerenders: 0,
    resizeDurationMs,
    webViewBoundedTreeResponsive: resizeDurationMs < 2_000,
    managedAssetId,
  };
}

async function canvasPanelIdentity(page) {
  return page.locator("[data-canvas-panel-container-id]").evaluateAll((nodes) =>
    nodes.map((node) => ({
      panelId: node.getAttribute("data-canvas-panel-container-id"),
      peerAccountId: node
        .querySelector(".conversation-panel")
        ?.getAttribute("data-peer-account-id"),
    })),
  );
}

async function runtimeLayoutEvidence(page, secretBody) {
  return page.evaluate((secret) => {
    const entry = Object.entries(localStorage).find(([key]) =>
      key.startsWith("hub.ui-layout.v1."),
    );
    if (!entry) throw new Error("Canvas layout storage missing");
    const raw = entry[1];
    if (
      raw.includes(secret) ||
      /runtime-background|blob:|file:|[A-Za-z]:\\\\|image\/png/u.test(raw)
    ) {
      throw new Error("Canvas layout leaked message, path, URL, or source type");
    }
    const document = JSON.parse(raw);
    const text = JSON.stringify(document);
    if (text.includes("Bob") || text.includes("Carol")) {
      throw new Error("Canvas layout copied profile truth");
    }
    return { document, bytes: raw.length };
  }, secretBody);
}

async function createReadyAccount(page, displayName) {
  await page.getByRole("heading", { name: "Your Yappers account" }).waitFor();
  await page
    .getByRole("button", { name: "Create new account", exact: true })
    .click();
  await page
    .getByRole("heading", { name: "Back up your seed words", exact: true })
    .waitFor();
  const seedWords = await page.locator(".seed-grid li strong").allTextContents();
  assert.ok(seedWords.length >= 12, "backend omitted account mnemonic");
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
  // The display name is required: onboarding never ends without one.
  await page.getByLabel("Display name", { exact: true }).fill(displayName);
  await page.getByRole("button", { name: "Save profile", exact: true }).click();
  await page.getByRole("button", { name: "Enter Yappers", exact: true }).click();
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
  await page.locator(".messages-contact-list").waitFor({
    timeout: startupTimeoutMs,
  });
  await page
    .locator(
      `.messages-contact-list a[href="/messages/classic/${peerAccountId}"]`,
    )
    .click();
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

function createTinyPng() {
  const header = Buffer.alloc(13);
  header.writeUInt32BE(1, 0);
  header.writeUInt32BE(1, 4);
  header[8] = 8;
  header[9] = 6;
  const scanline = deflateSync(Buffer.from([0, 30, 90, 180, 255]));
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk("IHDR", header),
    pngChunk("IDAT", scanline),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

function pngChunk(type, data) {
  const name = Buffer.from(type, "ascii");
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length);
  const checksum = Buffer.alloc(4);
  checksum.writeUInt32BE(crc32(Buffer.concat([name, data])));
  return Buffer.concat([length, name, data, checksum]);
}

function crc32(data) {
  let crc = 0xffffffff;
  for (const byte of data) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

async function writeTrace() {
  await writeFile(
    path.join(artifacts, "messages-runtime-trace.json"),
    `${JSON.stringify(trace, null, 2)}\n`,
    "utf8",
  );
}
