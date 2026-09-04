import assert from "node:assert/strict";
import { createHash, createHmac, randomBytes } from "node:crypto";
import { access, mkdir, readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

import {
  installBackupConfirmationObserver,
  readBackupConfirmationObserver,
} from "./runtime/backup-confirmation-observer.mjs";
import {
  assertFlow0Evidence,
  flow0EvidenceErrorCode,
  writeFlow0Evidence,
} from "./runtime/flow-0-evidence.mjs";
import { createFlow0MessageEntryCorrelation } from "./runtime/flow-0-message-entry-correlation.mjs";
import { classifyFlow0RevokedAttempt } from "./runtime/flow-0-revoke-correlation.mjs";
import {
  captureFlow0ProductCanonicalEvaluation,
  createFlow0ProductCanonicalCorrelation,
} from "./runtime/flow-0-product-canonical-correlation.mjs";
import {
  assertGitSourceStateUnchanged,
  loadBinaryProvenance,
  readCleanGitSourceState,
  resolveBinaryProvenanceFile,
  stageRuntimeBinary,
} from "./runtime/binary-provenance.mjs";

import {
  assertBytesAbsentFromDirectory,
  createRuntimeRoot,
  launchDesktopClient,
  pollUntil,
  prepareRuntimeClients,
  removeRuntimeRoot,
  stopDesktopClient,
  withTimeout,
} from "./runtime/harness.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const targetRoot = path.join(repoRoot, "target");
const executable =
  process.env.HUB_DESKTOP_EXE ?? path.join(targetRoot, "debug", "hub-desktop.exe");
const provenanceFile = resolveBinaryProvenanceFile(
  executable,
  process.env.HUB_DESKTOP_PROVENANCE,
);
const evidenceFile = path.join(
  targetRoot,
  "probe-evidence",
  "stage-4-flow-0-product-dom.json",
);
const startupTimeoutMs = 60_000;
const workflowTimeoutMs = 180_000;
const receiptTimeoutMs = 240_000;
const correlationTimeoutMs = 15_000;
const runId = `${process.pid}-${Date.now()}`;
const names = {
  a1: `Flow Owner ${runId}`,
  b: `Flow Peer ${runId}`,
  c: `Flow Pending ${runId}`,
};
const bodies = {
  paired: `flow0-paired-online-${runId}`,
  offline: `flow0-owner-offline-${runId}`,
  cancelled: `flow0-cancelled-${runId}`,
  active: `flow0-active-after-revoke-${runId}`,
  revoked: `flow0-revoked-author-${runId}`,
};

class SecretRegistry {
  #values = [];

  add(value) {
    if (typeof value !== "string" || value.length === 0) return;
    this.#values.push(value);
  }

  values() {
    return [...new Set(this.#values)];
  }

  clear() {
    this.#values.fill("");
    this.#values.length = 0;
  }
}

await access(executable);
const sourceState = await readCleanGitSourceState(repoRoot);
const executionHead = sourceState.sourceSha;
const provenance = await loadBinaryProvenance({
  executable,
  manifestFile: provenanceFile,
  expectedSourceSha: executionHead,
  expectedProfile: "debug",
});
const binarySha256 = provenance.binarySha256;
await mkdir(path.dirname(evidenceFile), { recursive: true });

const runtimeOwner = await createRuntimeRoot("hub-stage4-flow0-");
const clientById = new Map();
const apps = new Map();
const launchedApps = [];
const secrets = new SecretRegistry();
const tokenKey = randomBytes(32);
let runtimeExecutable = null;
const evidence = {
  complete: false,
  execution: {
    executionHead,
    runtimeSourceSha: provenance.sourceSha,
    binarySha256,
    harnessSha256: await sha256File(fileURLToPath(import.meta.url)),
    sharedHarnessSha256: await sha256File(
      fileURLToPath(new URL("./runtime/harness.mjs", import.meta.url)),
    ),
    isolatedClients: true,
    manualRetryCount: 0,
    productRetryActions: 0,
    teardownStatus: "failed",
    processLeak: true,
    redactionResult: "pending",
  },
  phases: [],
  backupFormCorrelation: null,
  backupLeafCorrelation: null,
  backupCorrelation: null,
  friendCorrelation: null,
  friendSyncDiagnostics: null,
  failureDiagnostics: null,
  messageEntryCorrelation: null,
  productCanonicalCorrelation: null,
  accountDevice: null,
  friendship: null,
  messages: null,
  relationshipControls: null,
  failure: null,
};
let rootSeed = "";
let primaryFailure = null;
let phase = "setup";

for (const body of Object.values(bodies)) secrets.add(body);
assertFlow0Evidence(evidence);
const invalidEvidenceProbe = structuredClone(evidence);
invalidEvidenceProbe.execution.manualRetryCount = 1;
assert.throws(() => assertFlow0Evidence(invalidEvidenceProbe));

try {
  const staged = await stageRuntimeBinary({
    sourceFile: executable,
    runtimeRoot: runtimeOwner.path,
    expectedBinarySha256: provenance.binarySha256,
  });
  runtimeExecutable = staged.executable;
  const clients = await prepareRuntimeClients(runtimeOwner, ["a1", "a2", "b", "c"]);
  for (const client of clients) clientById.set(client.clientId, client);

  phase = "account_backup_resume";
  await launch("a1");
  const pending = await beginAccountCreation(app("a1").page);
  rootSeed = pending.words.join(" ");
  secrets.add(rootSeed);
  rememberAccountSecrets(pending.snapshot);
  await stop("a1");
  await launch("a1");
  await finishAccountCreation(app("a1").page, names.a1, pending.words);
  pending.words.fill("");
  const a1Ready = readyAccount(await snapshot(app("a1").page));
  assert.equal(a1Ready.backupPending, false);
  assert.equal(a1Ready.isAdmin, true, "created owner was not root-capable");
  rememberAccountSecrets({ account: a1Ready });
  mark("account_backup_resume");

  phase = "independent_accounts";
  await Promise.all([launch("b"), launch("c")]);
  await Promise.all([
    createReadyAccount(app("b").page, names.b),
    createReadyAccount(app("c").page, names.c),
  ]);
  const bReady = readyAccount(await snapshot(app("b").page));
  const cReady = readyAccount(await snapshot(app("c").page));
  assert.notEqual(a1Ready.accountId, bReady.accountId);
  assert.notEqual(a1Ready.accountId, cReady.accountId);
  assert.notEqual(bReady.accountId, cReady.accountId);
  rememberAccountSecrets({ account: bReady });
  rememberAccountSecrets({ account: cReady });
  mark("independent_accounts");

  phase = "pair_and_restart_a2";
  await launch("a2");
  await pairDeviceVisible(app("a1").page, app("a2").page);
  const a2BeforeRestart = readyAccount(await snapshot(app("a2").page));
  assert.equal(a2BeforeRestart.accountId, a1Ready.accountId);
  assert.notEqual(a2BeforeRestart.deviceId, a1Ready.deviceId);
  assert.equal(a2BeforeRestart.isAdmin, false);
  rememberAccountSecrets({ account: a2BeforeRestart });
  await stop("a2");
  await launch("a2");
  await enterReadyShellWithDiagnostics(app("a2").page, "a2");
  const a2Ready = readyAccount(await snapshot(app("a2").page));
  assert.equal(a2Ready.accountId, a1Ready.accountId);
  assert.equal(a2Ready.deviceId, a2BeforeRestart.deviceId);
  assert.equal(a2Ready.deviceGeneration, a2BeforeRestart.deviceGeneration);
  assert.equal(a2Ready.isAdmin, false);
  evidence.accountDevice = {
    backupResumed: true,
    pairedAccountExact: true,
    pairedDeviceDistinct: true,
    pairedRestartExact: true,
    pairedRootSeedAbsent: null,
    revokedFutureAuthoringRejected: null,
    revokedAttemptDisposition: null,
    activeOwnerContinued: null,
  };
  mark("pair_and_restart_a2");

  phase = "friend_accept";
  const bInvite = await prepareFriendInvite(app("b").page);
  secrets.add(bInvite);
  const requestOutcome = await requestFriendVisible(app("a1").page, bInvite);
  await acceptFriendVisible(app("b").page, names.a1);
  await waitForContact(app("b").page, a1Ready.accountId, "accepted");
  await waitForAcceptedContactMatrix({
    requestOutcome,
    aAccountId: a1Ready.accountId,
    bAccountId: bReady.accountId,
  });
  evidence.friendship = { requestVisible: true, acceptedOnA1A2B: true };
  mark("friend_accept");

  phase = "online_paired_dm";
  await openConversationWithCorrelation({
    page: app("a2").page,
    ownerAccountId: a1Ready.accountId,
    peerAccountId: bReady.accountId,
    peerName: names.b,
  });
  await openConversation(app("b").page, a1Ready.accountId);
  const paired = await sendAndArchive(app("a2").page, bReady.accountId, bodies.paired);
  await waitForIncoming(app("b").page, a1Ready.accountId, bodies.paired, paired.packetId);
  await waitForVerified(app("a2").page, paired.deliveryId, bodies.paired);
  mark("online_paired_dm");

  phase = "offline_retry_cancel_restart";
  await stop("b");
  await openConversation(app("a1").page, bReady.accountId);
  const offline = await sendAndArchive(app("a1").page, bReady.accountId, bodies.offline);
  await assertPendingNotMailbox(app("a1").page, offline.deliveryId, bodies.offline);
  await retryVisible(app("a1").page, offline.deliveryId, bodies.offline);
  evidence.execution.productRetryActions += 1;
  const cancelled = await sendAndArchive(
    app("a1").page,
    bReady.accountId,
    bodies.cancelled,
  );
  await assertPendingNotMailbox(app("a1").page, cancelled.deliveryId, bodies.cancelled);
  await cancelVisible(app("a1").page, cancelled.deliveryId);
  await assertCancelled(app("a1").page, cancelled.deliveryId, cancelled.packetId);
  await stop("a1");
  await launch("a1");
  await enterReadyShellWithDiagnostics(app("a1").page, "a1");
  await assertCancelled(app("a1").page, cancelled.deliveryId, cancelled.packetId);
  await launch("b");
  await enterReadyShellWithDiagnostics(app("b").page, "b");
  await openConversation(app("b").page, a1Ready.accountId);
  await waitForIncoming(app("b").page, a1Ready.accountId, bodies.offline, offline.packetId);
  await openConversation(app("a1").page, bReady.accountId);
  await waitForVerified(app("a1").page, offline.deliveryId, bodies.offline);
  const bArchive = await conversation(app("b").page, a1Ready.accountId);
  assert.equal(countPacket(bArchive, offline.packetId), 1);
  assert.equal(countBody(bArchive, bodies.cancelled), 0);
  evidence.messages = {
    onlinePaired: summarizeMessage(paired),
    offlineOwner: summarizeMessage(offline),
    cancelledBeforeRecipientRestart: summarizeMessage(cancelled),
    archiveDeduplicated: true,
    mailboxTruth: "embedded_recipient_offline_deferred",
    signedReceiptSettlement: true,
  };
  mark("offline_retry_cancel_restart");

  phase = "ignore_and_block";
  await requestFriendVisible(app("c").page, bInvite);
  await choosePeopleAction(app("b").page, names.c, "Ignore");
  await waitForContact(app("b").page, cReady.accountId, "ignored");
  await choosePeopleAction(app("b").page, names.c, "Block");
  const blockDialog = app("b").page.getByRole("dialog", { name: "Block person" });
  await blockDialog.getByRole("button", { name: "Block", exact: true }).click();
  await waitForContact(app("b").page, cReady.accountId, "blocked");
  evidence.relationshipControls = { ignoredPending: true, blockedIgnored: true };
  mark("ignore_and_block");

  phase = "revoke_a2_and_continue";
  await revokeDeviceVisible(
    app("a1").page,
    a2Ready.deviceId,
    a2Ready.deviceGeneration,
  );
  await openConversation(app("a1").page, bReady.accountId);
  const active = await sendAndArchive(app("a1").page, bReady.accountId, bodies.active);
  await openConversation(app("b").page, a1Ready.accountId);
  await waitForIncoming(app("b").page, a1Ready.accountId, bodies.active, active.packetId);
  await openConversation(app("a1").page, bReady.accountId);
  await waitForVerified(app("a1").page, active.deliveryId, bodies.active);
  const rejectionBaseline = await senderAuthorityRejectionCount(app("b").page);
  const a2ActivityBefore = await oracle(app("a2").page, "get_recent_activity");
  const priorA2Deliveries = new Set(a2ActivityBefore.items.map((item) => item.deliveryId));
  const revokeDisposition = await attemptRevokedAuthoring({
    page: app("a2").page,
    recipientPage: app("b").page,
    peerAccountId: bReady.accountId,
    body: bodies.revoked,
    rejectionBaseline,
  });
  const retained = await conversation(app("b").page, a1Ready.accountId);
  const a2ActivityAfter = await oracle(app("a2").page, "get_recent_activity");
  const revokedItems = a2ActivityAfter.items.filter(
    (item) =>
      item.direction === "outgoing" &&
      item.packetKind === "generic" &&
      item.peerAccountId === bReady.accountId &&
      item.localDeviceId === a2Ready.deviceId &&
      item.localDeviceGeneration === a2Ready.deviceGeneration &&
      !priorA2Deliveries.has(item.deliveryId),
  );
  for (const item of revokedItems) {
    secrets.add(item.deliveryId);
    secrets.add(item.packetId);
  }
  const recipientPacketCount = revokedItems.reduce(
    (count, item) => count + countPacket(retained, item.packetId),
    0,
  );
  const verifiedReceipt = revokedItems.some((item) => item.state === "received");
  const finalDisposition = classifyFlow0RevokedAttempt({
    barrierDelivered: true,
    localRejected: revokeDisposition === "local_rejected",
    baselineSenderAuthorityCount: rejectionBaseline,
    currentSenderAuthorityCount: await senderAuthorityRejectionCount(app("b").page),
    recipientBodyCount: countBody(retained, bodies.revoked),
    recipientPacketCount,
    verifiedReceipt,
  });
  assert.equal(finalDisposition, revokeDisposition);
  if (finalDisposition === "remote_sender_authority") {
    assert.equal(revokedItems.length, 1, "revoked action did not create one exact Activity delivery");
    const [revokedItem] = revokedItems;
    assert.ok(revokedItem.deliveryId.length > 0 && revokedItem.packetId.length > 0);
    assert.ok(
      Number.isSafeInteger(revokedItem.deliveryRevision) && revokedItem.deliveryRevision >= 0,
    );
    assert.ok(
      Number.isSafeInteger(revokedItem.localDelivery?.attemptCount) &&
        revokedItem.localDelivery.attemptCount >= 1,
      "revoked Activity delivery has no network attempt",
    );
  } else {
    assert.equal(revokedItems.length, 0, "local revoke rejection created an Activity delivery");
  }
  assert.equal(countPacket(retained, paired.packetId), 1, "revoke erased accepted prefix");
  assert.equal(countBody(retained, bodies.cancelled), 0, "cancelled packet arrived after later barriers");
  evidence.accountDevice.revokedFutureAuthoringRejected = true;
  evidence.accountDevice.revokedAttemptDisposition = revokeDisposition;
  evidence.accountDevice.activeOwnerContinued = true;
  mark("revoke_a2_and_continue");

  assertNoPageErrors();
} catch (error) {
  primaryFailure = error;
  evidence.failure = { phase, code: flow0EvidenceErrorCode(error) };
} finally {
  const cleanupFailures = [];
  const stops = await Promise.allSettled([...apps.keys()].map((clientId) => stop(clientId)));
  for (const result of stops) {
    if (result.status === "rejected") cleanupFailures.push(result.reason);
  }
  evidence.execution.processLeak = apps.size !== 0;
  let redactionGreen = false;
  try {
    if (rootSeed !== "" && clientById.has("a2")) {
      await assertBytesAbsentFromDirectory(client("a2").runtimeDir, rootSeed);
      if (evidence.accountDevice !== null) evidence.accountDevice.pairedRootSeedAbsent = true;
    }
    for (const body of Object.values(bodies)) {
      for (const current of clientById.values()) {
        await assertBytesAbsentFromDirectory(current.dataDir, body);
      }
    }
    redactionGreen = true;
  } catch (error) {
    cleanupFailures.push(error);
  }
  try {
    await removeRuntimeRoot(runtimeOwner);
  } catch (error) {
    cleanupFailures.push(error);
  }
  try {
    await assertGitSourceStateUnchanged(repoRoot, executionHead);
  } catch (error) {
    cleanupFailures.push(error);
  }
  evidence.execution.processLeak = evidence.execution.processLeak || apps.size !== 0;
  evidence.execution.teardownStatus = cleanupFailures.length === 0 ? "complete" : "failed";
  evidence.execution.redactionResult = redactionGreen ? "green" : "failed";
  evidence.complete = primaryFailure === null && cleanupFailures.length === 0;
  try {
    await writeFlow0Evidence(evidenceFile, evidence, secrets.values());
  } catch (error) {
    cleanupFailures.push(error);
  }
  tokenKey.fill(0);
  rootSeed = "";
  secrets.clear();
  if (cleanupFailures.length > 0) {
    primaryFailure =
      primaryFailure === null
        ? new AggregateError(cleanupFailures, "Flow 0 cleanup failed")
        : new AggregateError(
            [primaryFailure, ...cleanupFailures],
            "Flow 0 failed and cleanup also failed",
          );
  }
}

if (primaryFailure !== null) throw primaryFailure;
process.stdout.write(`Stage 4 Flow 0 Product-DOM passed; evidence: ${evidenceFile}\n`);

async function launch(clientId) {
  assert.equal(apps.has(clientId), false, `${clientId} is already running`);
  assert.notEqual(runtimeExecutable, null, "runtime desktop executable was not staged");
  const current = await launchDesktopClient({
    client: client(clientId),
    executable: runtimeExecutable,
    chromium,
    startupTimeoutMs,
  });
  apps.set(clientId, current);
  launchedApps.push(current);
  return current;
}

async function stop(clientId) {
  const current = apps.get(clientId);
  if (current === undefined) return;
  await stopDesktopClient(current);
  apps.delete(clientId);
}

function app(clientId) {
  const current = apps.get(clientId);
  assert.ok(current, `${clientId} is not running`);
  return current;
}

function client(clientId) {
  const current = clientById.get(clientId);
  assert.ok(current, `missing client ${clientId}`);
  return current;
}

async function beginAccountCreation(page) {
  await page.getByRole("heading", { name: "Your Hub account", exact: true }).waitFor();
  await page.getByRole("button", { name: "Create new account", exact: true }).click();
  await page.getByRole("heading", { name: "Back up your seed words", exact: true }).waitFor();
  const words = await page.locator(".seed-grid li strong").allTextContents();
  assert.ok(words.length >= 12, "seed words were not visibly rendered");
  const current = await snapshot(page);
  assert.equal(current.account.backupPending, true);
  return { snapshot: current, words };
}

async function finishAccountCreation(page, displayName, expectedWords) {
  await page.getByRole("heading", { name: "Back up your seed words", exact: true }).waitFor({
    timeout: workflowTimeoutMs,
  });
  const resumedWords = await page.locator(".seed-grid li strong").allTextContents();
  assert.deepEqual(resumedWords, expectedWords, "backup resume changed seed words");
  await installBackupConfirmationObserver(page);
  await completeBackup(page, resumedWords, true);
  await waitForResumeConfirmation(page);
  await enterReadyShell(page);
  await updateProfileVisible(page, displayName);
  resumedWords.fill("");
}

async function createReadyAccount(page, displayName) {
  const started = await beginAccountCreation(page);
  secrets.add(started.words.join(" "));
  rememberAccountSecrets(started.snapshot);
  await completeBackupAndProfile(page, started.words, displayName);
  started.words.fill("");
}

async function completeBackupAndProfile(page, words, displayName) {
  await completeBackup(page, words);
  await page.getByRole("heading", { name: "Set up your profile", exact: true }).waitFor();
  await page.getByLabel("Display name", { exact: true }).fill(displayName);
  await page.getByRole("button", { name: "Save profile", exact: true }).click();
  await page.getByRole("button", { name: "Enter Hub", exact: true }).click();
  await waitForHome(page);
}

async function completeBackup(page, words, correlateForm = false) {
  await page.getByRole("button", { name: "I backed them up", exact: true }).click();
  const fields = page.locator(".verify-grid label");
  for (let index = 0; index < (await fields.count()); index += 1) {
    const field = fields.nth(index);
    const label = await field.locator("span").innerText();
    const position = Number.parseInt(label.match(/\d+/u)?.[0] ?? "", 10);
    assert.ok(Number.isInteger(position) && position > 0 && position <= words.length);
    await field.locator("input").fill(words[position - 1]);
  }
  const submit = page.getByRole("button", { name: "Verify and continue", exact: true });
  if (correlateForm) {
    evidence.backupFormCorrelation = await inspectBackupForm(fields, submit, words);
  }
  await submit.click();
}

async function inspectBackupForm(fields, submit, words) {
  const fieldCount = await fields.count();
  assert.ok(fieldCount <= 8, "backup verification field count exceeded harness bound");
  let labelsParsed = fieldCount === 3;
  let valuesMatchExpected = fieldCount === 3;
  for (let index = 0; index < fieldCount; index += 1) {
    const field = fields.nth(index);
    const label = await field.locator("span").innerText();
    const position = Number.parseInt(label.match(/\d+/u)?.[0] ?? "", 10);
    if (!Number.isInteger(position) || position <= 0 || position > words.length) {
      labelsParsed = false;
      valuesMatchExpected = false;
      continue;
    }
    if ((await field.locator("input").inputValue()) !== words[position - 1]) {
      valuesMatchExpected = false;
    }
  }
  return {
    fieldCount,
    labelsParsed,
    valuesMatchExpected,
    submitEnabled: await submit.isEnabled(),
  };
}

async function waitForResumeConfirmation(page) {
  let last = null;
  let leaf = null;
  try {
    const terminal = await pollUntil(
      async () => {
        leaf = await readBackupConfirmationObserver(page);
        evidence.backupLeafCorrelation = leaf;
        if (leaf.terminal === "pending") {
          const homeVisible = await page
            .getByRole("heading", { name: "Home", exact: true })
            .isVisible()
            .catch(() => false);
          const finalizationVisible = await page
            .getByRole("heading", { name: "Your Hub is ready", exact: true })
            .isVisible()
            .catch(() => false);
          last = {
            action: "confirm_submitted",
            visibleStage: homeVisible ? "home" : finalizationVisible ? "finalization" : "unknown",
            visibleError: "none",
            buttonState: "unknown",
            accountState: "unknown",
            backupPending: null,
            disposition: homeVisible
              ? "home_visible"
              : finalizationVisible
                ? "finalization_visible"
                : "observing",
          };
          return last.disposition === "observing" ? null : last;
        }
        last = await captureBackupCorrelation(page, leaf.terminal !== "pending");
        if (leaf.terminal === "typed_error") {
          last.disposition = "command_typed_error";
          return last;
        }
        return last.disposition === "observing" ? null : last;
      },
      { timeoutMs: 15_000, message: "backup confirmation correlation deadline elapsed" },
    );
    evidence.backupCorrelation = terminal;
    if (!["home_visible", "finalization_visible"].includes(terminal.disposition)) {
      throw Object.assign(new Error("backup confirmation did not reach product"), {
        code: `backup_${terminal.disposition}`,
      });
    }
  } catch (error) {
    if (last?.disposition === "observing") {
      last.disposition =
        leaf?.terminal === "pending" && leaf.started
          ? "command_in_flight"
          : leaf?.terminal === "pending"
            ? "command_not_invoked"
          : leaf?.terminal === "typed_error"
            ? "command_typed_error"
            : last.backupPending === false
              ? "canonical_complete_route_missing"
              : last.buttonState === "ready" && last.backupPending === true
                ? "settled_pending_without_error"
                : "transition_unresolved";
    }
    if (leaf?.terminal === "pending" && !leaf.started) {
      const domOnly = await captureBackupCorrelation(page, false).catch(() => null);
      if (domOnly !== null) {
        if (["home_visible", "finalization_visible"].includes(domOnly.disposition)) {
          evidence.backupCorrelation = domOnly;
          return;
        }
        domOnly.disposition = "command_not_invoked";
        last = domOnly;
      }
    }
    evidence.backupCorrelation = last ?? {
      action: "confirm_submitted",
      visibleStage: "unknown",
      visibleError: "none",
      buttonState: "unknown",
      accountState: "unknown",
      backupPending: null,
      disposition: "capture_unavailable",
    };
    if (errorCode(error) !== "flow0_failed") throw error;
    throw Object.assign(new Error("backup confirmation correlation failed"), {
      code: `backup_${evidence.backupCorrelation.disposition}`,
    });
  }
}

async function captureBackupCorrelation(page, allowSnapshot) {
  const homeVisible = await page
    .getByRole("heading", { name: "Home", exact: true })
    .isVisible()
    .catch(() => false);
  const profileVisible = await page
    .getByRole("heading", { name: "Set up your profile", exact: true })
    .isVisible()
    .catch(() => false);
  const finalizationVisible = await page
    .getByRole("heading", { name: "Your Hub is ready", exact: true })
    .isVisible()
    .catch(() => false);
  const recoveryVisible = await page
    .getByRole("heading", { name: "Account recovery required", exact: true })
    .isVisible()
    .catch(() => false);
  const verifyVisible = await page
    .getByRole("heading", { name: "Verify your backup", exact: true })
    .isVisible()
    .catch(() => false);
  const verifyingVisible = await page
    .getByRole("button", { name: "Verifying", exact: true })
    .isVisible()
    .catch(() => false);
  const readyVisible = await page
    .getByRole("button", { name: "Verify and continue", exact: true })
    .isVisible()
    .catch(() => false);
  const visibleError = await classifyBackupError(page);
  let accountState = "unknown";
  let backupPending = null;
  if (allowSnapshot && !verifyingVisible) {
    const current = await snapshot(page).catch(() => null);
    if (current?.account?.state === "ready") {
      accountState = "ready";
      backupPending = current.account.backupPending;
    } else if (current?.account?.state === "recovery_required") {
      accountState = "recovery_required";
    } else if (current?.account?.state === "uninitialized") {
      accountState = "uninitialized";
    }
  }
  const visibleStage = homeVisible
    ? "home"
    : finalizationVisible
      ? "finalization"
      : profileVisible
        ? "profile"
        : recoveryVisible
          ? "recovery"
          : verifyVisible
            ? "verify_backup"
            : "unknown";
  const buttonState = verifyingVisible ? "verifying" : readyVisible ? "ready" : "absent";
  let disposition = "observing";
  if (homeVisible) disposition = "home_visible";
  else if (finalizationVisible) disposition = "finalization_visible";
  else if (visibleError !== "none") disposition = "visible_error";
  else if (recoveryVisible) disposition = "recovery_required";
  return {
    action: "confirm_submitted",
    visibleStage,
    visibleError,
    buttonState,
    accountState,
    backupPending,
    disposition,
  };
}

async function classifyBackupError(page) {
  const error = page.locator(".backup-flow .form-error").first();
  if ((await error.count()) === 0 || !(await error.isVisible())) return "none";
  const text = await error.textContent();
  switch (text?.trim()) {
    case undefined:
    case null:
    case "":
      return "none";
    case "The requested words did not match.":
      return "words_mismatch";
    case "This backup step is no longer pending.":
      return "not_pending";
    case "Recovery words could not be reopened.":
      return "resume_failed";
    case "The backup challenge could not be opened safely.":
      return "response_invalid";
    default:
      return "other_visible_error";
  }
}

async function updateProfileVisible(page, displayName) {
  await page.getByRole("link", { name: "Settings", exact: true }).click();
  await page.getByRole("link", { name: "Profile", exact: true }).click();
  await page.getByRole("heading", { name: "Profile", exact: true }).waitFor();
  const form = page.locator(".settings-profile-form");
  await form.getByLabel("Display name", { exact: true }).fill(displayName);
  await form.getByRole("button", { name: "Save", exact: true }).click();
  await form.locator(".settings-result").waitFor({ timeout: workflowTimeoutMs });
  await pollUntil(
    async () => {
      const current = await snapshot(page);
      return current.account.state === "ready" &&
        current.account.profile?.displayName === displayName
        ? true
        : null;
    },
    { timeoutMs: workflowTimeoutMs, message: "resumed account profile did not become canonical" },
  );
}

async function enterReadyShell(page) {
  const home = page.getByRole("heading", { name: "Home", exact: true });
  if (!(await home.isVisible().catch(() => false))) {
    const enter = page.getByRole("button", { name: "Enter Hub", exact: true });
    if (await enter.isVisible().catch(() => false)) await enter.click();
  }
  await waitForHome(page);
}

async function enterReadyShellWithDiagnostics(page, clientId) {
  try {
    await enterReadyShell(page);
  } catch (error) {
    evidence.failureDiagnostics = [await captureRuntimeReadinessDiagnostic(page, clientId)];
    throw error;
  }
}

async function captureRuntimeReadinessDiagnostic(page, clientId) {
  let current;
  try {
    current = await withTimeout(
      snapshot(page),
      5_000,
      "Flow 0 readiness snapshot timed out",
    );
  } catch {
    return {
      clientId,
      diagnosticStatus: "unavailable",
      diagnosticReason: "snapshot_unavailable",
      networkState: "unavailable",
      networkFailure: null,
      aggregateState: "unavailable",
      childState: "unavailable",
      startupFailureCode: null,
      mailboxState: "unavailable",
    };
  }
  const networkState = current?.backend?.network?.state ?? null;
  const mailboxState = current?.backend?.mailbox?.state ?? null;

  let diagnostic;
  try {
    diagnostic = await withTimeout(
      oracle(page, "get_space_network_diagnostic", { spaceId: null }),
      5_000,
      "Flow 0 readiness diagnostic timed out",
    );
  } catch (error) {
    return {
      clientId,
      diagnosticStatus: "unavailable",
      diagnosticReason:
        error?.name === "RuntimeOperationTimeoutError" ? "invoke_timeout" : "invoke_failed",
      networkState,
      networkFailure: null,
      aggregateState: "unavailable",
      childState: "unavailable",
      startupFailureCode: null,
      mailboxState,
    };
  }
  const events = Array.isArray(diagnostic?.lifecycle?.events)
    ? diagnostic.lifecycle.events
    : [];
  const latestStart = events.findLast((event) => event?.operation === "full_start");
  return {
    clientId,
    diagnosticStatus: "available",
    diagnosticReason: "captured",
    networkState,
    networkFailure:
      typeof diagnostic?.networkFailure === "string" ? diagnostic.networkFailure : null,
    aggregateState: diagnostic?.networkOwner ?? null,
    childState:
      typeof latestStart?.childRuntime === "string" ? latestStart.childRuntime : "unavailable",
    startupFailureCode:
      typeof latestStart?.primaryOutcome === "string" &&
      latestStart.primaryOutcome !== "completed"
        ? latestStart.primaryOutcome
        : null,
    mailboxState,
  };
}

async function waitForHome(page) {
  await page.getByRole("heading", { name: "Home", exact: true }).waitFor({
    timeout: workflowTimeoutMs,
  });
  await page
    .locator(".home-runtime")
    .getByRole("heading", { name: "Network runtime is running", exact: true })
    .waitFor({ timeout: workflowTimeoutMs });
}

async function pairDeviceVisible(ownerPage, joinerPage) {
  await joinerPage.getByRole("button", { name: "Pair this device", exact: true }).click();
  await joinerPage.getByRole("img", { name: "Device pairing QR code", exact: true }).waitFor();
  const pairingCode = await copyProductText(
    joinerPage,
    "Copy pairing code",
    (value) => value.length > 32,
  );
  secrets.add(pairingCode);
  await ownerPage.getByRole("link", { name: "Devices", exact: true }).click();
  const pairButton = ownerPage.getByRole("button", { name: "Pair device", exact: true });
  await pollUntil(async () => (!(await pairButton.isDisabled()) ? true : null), {
    timeoutMs: workflowTimeoutMs,
    message: "owner never became pairing-ready",
  });
  await pairButton.click();
  const dialog = ownerPage.getByRole("dialog", { name: "Pair new device", exact: true });
  await dialog.getByLabel("Pairing code", { exact: true }).fill(pairingCode);
  await dialog.getByRole("button", { name: "Pair", exact: true }).click();
  await dialog.getByText("Device authorization started", { exact: true }).waitFor({
    timeout: workflowTimeoutMs,
  });
  await dialog
    .getByRole("status")
    .getByRole("button", { name: "Close", exact: true })
    .click();
  await clearClipboard(joinerPage);
  await joinerPage.getByRole("button", { name: "Enter Hub", exact: true }).waitFor({
    timeout: receiptTimeoutMs,
  });
  await joinerPage.getByRole("button", { name: "Enter Hub", exact: true }).click();
  await waitForHome(joinerPage);
}

async function copyProductText(page, buttonName, predicate) {
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]).catch(() => {});
  await clearClipboard(page);
  await page.getByRole("button", { name: buttonName, exact: true }).click();
  return pollUntil(
    async () => {
      const value = await page.evaluate(() => navigator.clipboard.readText());
      return predicate(value) ? value : null;
    },
    { timeoutMs: workflowTimeoutMs, message: `${buttonName} did not publish clipboard text` },
  );
}

async function clearClipboard(page) {
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]).catch(() => {});
  await page.evaluate(() => navigator.clipboard.writeText(""));
  const value = await page.evaluate(() => navigator.clipboard.readText());
  assert.equal(value, "", "clipboard bearer cleanup failed");
}

async function prepareFriendInvite(page) {
  await openPeople(page);
  const prepare = page.getByRole("button", { name: "Retry friend invite", exact: true });
  if (await prepare.isVisible().catch(() => false)) await prepare.click();
  await pollUntil(
    async () => {
      const value = await page.locator(".friend-code-actions strong").textContent().catch(() => null);
      return value?.startsWith("hubfriend2:") ? true : null;
    },
    { timeoutMs: workflowTimeoutMs, message: "friend invite did not become visible" },
  );
  return copyProductText(page, "Copy friend invite", (value) => value.startsWith("hubfriend2:"));
}

async function requestFriendVisible(page, friendInvite) {
  await openPeople(page);
  await page.getByRole("button", { name: "Add person", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Add person", exact: true });
  await dialog.getByRole("textbox", { name: "Friend invite", exact: true }).fill(friendInvite);
  await clearClipboard(page);
  await dialog.getByRole("button", { name: "Send request", exact: true }).click();
  const outcome = page.locator(".friend-request-outcome[data-outcome]");
  await outcome.waitFor({ timeout: workflowTimeoutMs });
  const value = await outcome.evaluate((element) => ({
    outcome: element.getAttribute("data-outcome"),
    deliveryPath: element.getAttribute("data-delivery-path"),
    outboxPending: element.getAttribute("data-outbox-pending") === "true",
  }));
  assert.match(value.outcome ?? "", /^(direct_verified|mailbox_submitted|deferred|degraded)$/u);
  assert.match(value.deliveryPath ?? "", /^(direct_receipt|mailbox_submitted|deferred)$/u);
  return value;
}

async function waitForAcceptedContactMatrix({ requestOutcome, aAccountId, bAccountId }) {
  let last = {
    requestOutcome: requestOutcome.outcome,
    requestDeliveryPath: requestOutcome.deliveryPath,
    requestOutboxPending: requestOutcome.outboxPending,
    a1: "not_observed",
    a2: "not_observed",
    b: "not_observed",
  };
  evidence.friendCorrelation = last;
  try {
    await pollUntil(
      async () => {
        const results = await Promise.allSettled([
          contactProjection(app("a1").page, bAccountId),
          contactProjection(app("a2").page, bAccountId),
          contactProjection(app("b").page, aAccountId),
        ]);
        const [a1, a2, b] = results.map((result) =>
          result.status === "fulfilled" ? result.value : "query_error",
        );
        last = {
          requestOutcome: requestOutcome.outcome,
          requestDeliveryPath: requestOutcome.deliveryPath,
          requestOutboxPending: requestOutcome.outboxPending,
          a1,
          a2,
          b,
        };
        evidence.friendCorrelation = last;
        return a1 === "accepted" && a2 === "accepted" && b === "accepted" ? true : null;
      },
      { timeoutMs: receiptTimeoutMs, message: "accepted contact matrix did not converge" },
    );
  } catch (error) {
    evidence.friendCorrelation = last;
    evidence.friendSyncDiagnostics = {
      a1: await captureAccountSyncDiagnostic(app("a1").page),
      a2: await captureAccountSyncDiagnostic(app("a2").page),
    };
    throw Object.assign(new Error("accepted contact matrix did not converge"), {
      code: "friend_accept_convergence",
      cause: error,
    });
  }
}

async function captureAccountSyncDiagnostic(page) {
  let value;
  try {
    value = await withTimeout(
      oracle(page, "get_account_sync_diagnostic"),
      5_000,
      "account sync diagnostic query timed out",
    );
  } catch {
    return { state: "query_failed" };
  }
  if (value === null || value === undefined) return { state: "not_observed" };
  const report = value.report;
  if (typeof report !== "object" || report === null) return { state: "invalid_shape" };
  const counts = {};
  for (const key of [
    "routesConsidered",
    "succeeded",
    "deferred",
    "failed",
    "documentsProcessed",
    "localStateFailures",
    "routeUnavailableFailures",
    "peerAuthorityFailures",
    "catalogFailures",
    "peerGovernanceFailures",
    "deviceSyncFailures",
    "manifestRefreshFailures",
    "runtimeTaskFailures",
    "attemptTimeoutFailures",
  ]) {
    if (!Number.isSafeInteger(report[key]) || report[key] < 0 || report[key] > 0xffff_ffff) {
      return { state: "invalid_shape" };
    }
    counts[key] = report[key];
  }
  if (!/^(startup|account_mutation|interval|route_upsert|recovery_coalesced)$/u.test(value.trigger)) {
    return { state: "invalid_shape" };
  }
  if (!Array.isArray(value.deviceSync)) return { state: "invalid_shape" };
  const deviceSync = [];
  for (const item of value.deviceSync.slice(-8)) {
    if (
      typeof item !== "object" ||
      item === null ||
      !/^(inbound|outbound|internal)$/u.test(item.direction) ||
      !/^(connected|accepted|rejected|malformed|invalid_signature|timed_out|rate_limited|retry_scheduled|transport_error|progress|completed|cancelled|authority_recovery_required|authority_unavailable|authority_conflict)$/u.test(
        item.outcome,
      ) ||
      !(item.failureCode === null ||
        (Number.isSafeInteger(item.failureCode) && item.failureCode >= 0 && item.failureCode <= 0xffff)) ||
      !Number.isSafeInteger(item.byteCount) ||
      item.byteCount < 0
    ) {
      return { state: "invalid_shape" };
    }
    deviceSync.push({
      direction: item.direction,
      outcome: item.outcome,
      failureCode: item.failureCode,
      byteCount: item.byteCount,
    });
  }
  let accountSyncRoutes = null;
  let unresolvedAccountSyncDevices = null;
  if (value.routes !== null && value.routes !== undefined) {
    accountSyncRoutes = value.routes.accountSyncRoutes;
    unresolvedAccountSyncDevices = value.routes.unresolvedAccountSyncDevices;
    if (
      !Number.isSafeInteger(accountSyncRoutes) ||
      accountSyncRoutes < 0 ||
      accountSyncRoutes > 0xffff ||
      !Number.isSafeInteger(unresolvedAccountSyncDevices) ||
      unresolvedAccountSyncDevices < 0 ||
      unresolvedAccountSyncDevices > 0xffff
    ) {
      return { state: "invalid_shape" };
    }
  }
  return {
    state: "observed",
    trigger: value.trigger,
    ...counts,
    accountSyncRoutes,
    unresolvedAccountSyncDevices,
    deviceSync,
  };
}

async function contactProjection(page, accountId) {
  const account = readyAccount(await snapshot(page));
  const contact = account.contacts.find((item) => item.accountId === accountId);
  return contact === undefined ? "missing" : contact.state;
}

async function acceptFriendVisible(page, displayName) {
  await openPeople(page);
  await page.getByRole("tab", { name: /^Pending\b/u }).click();
  await page.getByRole("button", { name: `Accept ${displayName}`, exact: true }).click();
}

async function choosePeopleAction(page, displayName, action) {
  await openPeople(page);
  await page
    .getByRole("tab", { name: action === "Ignore" ? /^Pending\b/u : /^Ignored\b/u })
    .click();
  await page.getByRole("button", { name: `More actions for ${displayName}`, exact: true }).click();
  await page.getByRole("menuitem", { name: action, exact: true }).click();
}

async function openPeople(page) {
  await page.getByRole("link", { name: "People", exact: true }).click();
  await page.getByRole("heading", { name: "People", exact: true }).waitFor({
    timeout: workflowTimeoutMs,
  });
}

async function observeProductCanonicalCommandLens(page, peerAccountId) {
  const dialog = page.getByRole("dialog", { name: "Command Lens", exact: true });
  const query = dialog.getByRole("combobox", { name: "Command Lens" });
  let record = null;
  let queryCleared = false;
  let commandClosed = false;
  let failure = null;
  let cause = null;
  const remember = (code, error) => {
    if (failure === null) {
      failure = code;
      cause = error;
    }
  };
  try {
    await page.keyboard.press("Control+K");
    await dialog.waitFor({ timeout: correlationTimeoutMs });
    await query.fill(peerAccountId);
    const optionIds = [
      `person:${peerAccountId}`,
      `message:${peerAccountId}`,
    ];
    const optionDomIds = optionIds.map(commandOptionDomId);
    await page.waitForFunction(
      ({ expectedQuery, expectedOptionIds }) => {
        const input = document.querySelector("#command-lens input[role='combobox']");
        return (
          input instanceof HTMLInputElement &&
          input.value === expectedQuery &&
          expectedOptionIds.every((id) => document.getElementById(id) !== null)
        );
      },
      { expectedQuery: peerAccountId, expectedOptionIds: optionDomIds },
      { timeout: correlationTimeoutMs },
    );
    record = await captureFlow0ProductCanonicalEvaluation(page, {
      enabled: true,
      evaluationId: 1,
      capacity: 8,
      expectedQuery: peerAccountId,
      exactOptions: [
        { kind: "people", domId: optionDomIds[0] },
        { kind: "messages", domId: optionDomIds[1] },
      ],
    });
    if (record.product.status !== "completed" || record.observer === null) {
      remember("product_canonical_command_capture_unavailable");
    }
  } catch (error) {
    remember("product_canonical_command_capture_unavailable", error);
  } finally {
    try {
      if ((await query.count()) === 1) {
        await query.fill("");
        queryCleared = (await query.inputValue()) === "";
      }
    } catch (error) {
      remember("product_canonical_command_cleanup_failed", error);
    }
    try {
      await page.keyboard.press("Escape");
      if ((await dialog.count()) === 1) {
        await dialog.waitFor({ state: "detached", timeout: correlationTimeoutMs });
      }
      commandClosed = (await dialog.count()) === 0;
    } catch (error) {
      remember("product_canonical_command_cleanup_failed", error);
    }
    if (!queryCleared || !commandClosed) {
      remember("product_canonical_command_cleanup_failed");
    }
  }
  return {
    record,
    cleanup: { queryCleared, commandClosed },
    failure,
    cause,
  };
}

function commandOptionDomId(id) {
  return `command-option-${id.replace(/[^A-Za-z0-9_-]/gu, "-")}`;
}

async function openConversationWithCorrelation({
  page,
  ownerAccountId,
  peerAccountId,
  peerName,
}) {
  const current = await snapshot(page);
  const account = readyAccount(current);
  const matrix = evidence.friendCorrelation;
  assert.notEqual(matrix, null, "accepted contact matrix evidence is missing");
  const runSecret = randomBytes(32);
  const correlation = createFlow0MessageEntryCorrelation({
    runSecret,
    registerSecret: (value) => secrets.add(value),
  });
  runSecret.fill(0);
  let productCorrelation = null;
  try {
  correlation.reset();
  correlation.begin({
    ownerAccountId,
    peerAccountId,
    expectedDisplayName: peerName,
    canonicalRevision: current.revision,
    acceptedOnA1: matrix.a1 === "accepted",
    acceptedOnA2: matrix.a2 === "accepted",
    acceptedOnB: matrix.b === "accepted",
    canonicalContacts: account.contacts,
  });

  let failure = null;
  const rememberFailure = (code, cause) => {
    if (failure === null) {
      failure = Object.assign(new Error("message-entry correlation stopped"), {
        code,
        cause,
      });
    }
  };

  const lens = await observeProductCanonicalCommandLens(page, peerAccountId);
  if (lens.failure !== null) {
    rememberFailure(lens.failure, lens.cause);
  }

  const acceptedTab = page.getByRole("tab", { name: /^Accepted\b/u });
  try {
    await openPeople(page);
    await acceptedTab.click();
  } catch (error) {
    rememberFailure("message_entry_people_unavailable", error);
  }
  let tabObservation = { visible: false, selected: false };
  try {
    const count = await acceptedTab.count();
    tabObservation = {
      visible: count === 1 && (await acceptedTab.isVisible()),
      selected:
        count === 1 && (await acceptedTab.getAttribute("aria-selected")) === "true",
    };
  } catch (error) {
    rememberFailure("message_entry_capture_unavailable", error);
  }
  correlation.recordAcceptedTab(tabObservation);
  let peopleSearch = "";
  let peopleSearchObserved = false;
  try {
    const search = page.getByRole("searchbox", { name: "Search people", exact: true });
    if ((await search.count()) !== 1) {
      rememberFailure("product_canonical_people_capture_unavailable");
    } else {
      peopleSearch = await search.inputValue();
      peopleSearchObserved = true;
    }
  } catch (error) {
    rememberFailure("product_canonical_people_capture_unavailable", error);
  }
  try {
    if (lens.record === null) {
      throw new Error("evaluation-owned terminal evidence is missing");
    }
    const productRunSecret = randomBytes(32);
    productCorrelation = createFlow0ProductCanonicalCorrelation({
      runSecret: productRunSecret,
      registerSecret: (value) => secrets.add(value),
    });
    productRunSecret.fill(0);
    productCorrelation.reset();
    productCorrelation.begin({ ownerAccountId, peerAccountId });
    productCorrelation.recordEvaluation(lens.record);
    productCorrelation.recordPeopleState({
      searchObserved: peopleSearchObserved,
      search: peopleSearch,
      acceptedTabVisible: tabObservation.visible,
      acceptedTabSelected: tabObservation.selected,
    });
    evidence.productCanonicalCorrelation = productCorrelation.seal();
    if (!evidence.productCanonicalCorrelation.frontendCanonicalSawAcceptedPeer) {
      rememberFailure("product_canonical_not_ready");
    }
  } catch (error) {
    rememberFailure("product_canonical_capture_unavailable", error);
  }

  let rowObservation = {
    accountScopedRowCount: 0,
    renderedName: null,
    action: { count: 0, visible: false, enabled: false, accessibleName: null },
  };
  try {
    rowObservation = await observeContactRow(page, peerAccountId);
  } catch (error) {
    rememberFailure("message_entry_capture_unavailable", error);
  }
  correlation.recordDomRow(rowObservation);

  const observedActionName = rowObservation.action.accessibleName;
  const messageAction =
    rowObservation.accountScopedRowCount === 1 &&
    rowObservation.action.count === 1 &&
    typeof observedActionName === "string"
      ? page
          .locator(
            `.friends-main .contact-row[data-contact-account-id=${JSON.stringify(peerAccountId)}]`,
          )
          .getByRole("button", { name: observedActionName, exact: true })
      : null;
  correlation.recordAction(rowObservation.action);

  let clickDispatched = false;
  if (failure === null) {
    if (messageAction === null) {
      rememberFailure("message_entry_action_unavailable");
    } else {
      try {
        await messageAction.click();
        clickDispatched = true;
      } catch (error) {
        rememberFailure("message_entry_action_unavailable", error);
      }
    }
  }
  correlation.recordClick({ dispatched: clickDispatched });

  const draft = page.getByRole("textbox", { name: "Message draft", exact: true });
  if (clickDispatched) {
    try {
      await draft.waitFor({ timeout: workflowTimeoutMs });
    } catch (error) {
      rememberFailure("message_entry_transition_unavailable", error);
    }
  }

  let routeCount = 0;
  try {
    routeCount = await observeExactPeerRouteCount(page, peerAccountId);
  } catch (error) {
    rememberFailure("message_entry_capture_unavailable", error);
  }
  let acceptedEligibility = false;
  try {
    acceptedEligibility =
      (await contactProjection(page, peerAccountId)) === "accepted";
  } catch (error) {
    rememberFailure("message_entry_capture_unavailable", error);
  }
  correlation.recordHandoff({
    classicSelected: routeCount === 1,
    canvasObservationAvailable: false,
    canvasSelected: false,
    expectedTargetObserved: routeCount === 1,
    acceptedEligibility,
  });

  let draftObservation = { count: 0, visible: false, enabled: false };
  try {
    const count = saturatingDomCount(await draft.count());
    draftObservation = {
      count,
      visible: count === 1 && (await draft.isVisible()),
      enabled: count === 1 && (await draft.isEnabled()),
    };
  } catch (error) {
    rememberFailure("message_entry_capture_unavailable", error);
  }
  correlation.recordDraft(draftObservation);

  const result = correlation.seal();
  evidence.messageEntryCorrelation = result;
  if (failure !== null) throw failure;
  if (!result.readyForOnlinePairedDm) {
    throw Object.assign(new Error("message-entry correlation did not reach the draft"), {
      code: "message_entry_not_ready",
    });
  }
  } finally {
    productCorrelation?.clear();
    correlation.clear();
  }
}

async function observeContactRow(page, peerAccountId) {
  return page.locator(".friends-main .contact-row[data-contact-account-id]").evaluateAll(
    (rows, expectedPeer) => {
      const matching = rows.filter(
        (row) => row.getAttribute("data-contact-account-id") === expectedPeer,
      );
      const renderedName =
        matching.length === 1
          ? matching[0].querySelector(".contact-name strong")?.textContent ?? null
          : null;
      const actions =
        matching.length === 1
          ? [...matching[0].querySelectorAll("button.contact-action")].filter(
              (button) => button.getAttribute("title") === "Message",
            )
          : [];
      const action = actions.length === 1 ? actions[0] : null;
      const actionStyle = action === null ? null : getComputedStyle(action);
      const actionRect = action === null ? null : action.getBoundingClientRect();
      return {
        accountScopedRowCount: matching.length >= 2 ? 2 : matching.length,
        renderedName,
        action: {
          count: actions.length >= 2 ? 2 : actions.length,
          visible:
            action !== null &&
            actionStyle?.display !== "none" &&
            actionStyle?.visibility !== "hidden" &&
            actionRect !== null &&
            actionRect.width > 0 &&
            actionRect.height > 0,
          enabled: action instanceof HTMLButtonElement && !action.disabled,
          accessibleName: action?.getAttribute("aria-label") ?? null,
        },
      };
    },
    peerAccountId,
  );
}

async function observeExactPeerRouteCount(page, peerAccountId) {
  return page.locator("[data-peer-account-id]").evaluateAll(
    (routes, expectedPeer) => {
      const count = routes.filter(
        (route) => route.getAttribute("data-peer-account-id") === expectedPeer,
      ).length;
      return count >= 2 ? 2 : count;
    },
    peerAccountId,
  );
}

function saturatingDomCount(value) {
  assert.ok(Number.isSafeInteger(value) && value >= 0);
  return value >= 2 ? 2 : value;
}

async function openConversation(page, peerAccountId) {
  await openPeople(page);
  await page.getByRole("tab", { name: /^Accepted\b/u }).click();
  const row = page.locator(
    `.friends-main .contact-row[data-contact-account-id=${JSON.stringify(peerAccountId)}]`,
  );
  await row.waitFor({ timeout: workflowTimeoutMs });
  await row.locator('button.contact-action[title="Message"]').click();
  await page.getByRole("textbox", { name: "Message draft", exact: true }).waitFor({
    timeout: workflowTimeoutMs,
  });
}

async function sendAndArchive(page, peerAccountId, body) {
  const before = await conversation(page, peerAccountId);
  await page.getByRole("textbox", { name: "Message draft", exact: true }).fill(body);
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await page.getByText(body, { exact: true }).waitFor({ timeout: workflowTimeoutMs });
  const message = await pollUntil(
    async () => {
      const current = await conversation(page, peerAccountId);
      const matches = current.messages.filter(
        (item) => item.direction === "outgoing" && item.text === body,
      );
      return matches.length === 1 ? matches[0] : null;
    },
    { timeoutMs: workflowTimeoutMs, message: "outgoing archive did not contain one effect" },
  );
  assert.equal(countBody(before, body), 0);
  secrets.add(message.deliveryId);
  secrets.add(message.packetId);
  await assertInitialAttempt(page, message.deliveryId, message.packetId);
  return message;
}

async function waitForIncoming(page, peerAccountId, body, packetId) {
  await page.getByText(body, { exact: true }).waitFor({ timeout: receiptTimeoutMs });
  const current = await pollUntil(
    async () => {
      const pageValue = await conversation(page, peerAccountId);
      return countPacket(pageValue, packetId) === 1 ? pageValue : null;
    },
    { timeoutMs: receiptTimeoutMs, message: "recipient archive did not converge exactly once" },
  );
  assert.equal(countBody(current, body), 1);
}

async function waitForVerified(page, deliveryId, body) {
  await pollUntil(
    async () => {
      const item = await activityItem(page, deliveryId);
      return item !== null && ["sent", "received"].includes(item.state) &&
        item.localDelivery?.terminalAtMs !== null
        ? item
        : null;
    },
    { timeoutMs: receiptTimeoutMs, message: "signed receipt did not settle delivery" },
  );
  const bubble = page.locator(".message-bubble").filter({ hasText: body });
  await bubble.locator('.message-delivery[data-delivery-state="verified"]').waitFor({
    timeout: receiptTimeoutMs,
  });
  await bubble.getByText("Receipt verified", { exact: true }).waitFor();
}

async function assertPendingNotMailbox(page, deliveryId, body) {
  await pollUntil(
    async () => {
      const item = await activityItem(page, deliveryId);
      return item !== null && ["pending", "retrying"].includes(item.state) &&
        item.localDelivery?.terminalAtMs === null
        ? item
        : null;
    },
    { timeoutMs: workflowTimeoutMs, message: "offline delivery did not remain pending" },
  );
  const bubble = page.locator(".message-bubble").filter({ hasText: body });
  const deliveryState = await pollUntil(
    async () => {
      const delivery = bubble.locator(".message-delivery");
      if ((await delivery.count()) !== 1 || !(await delivery.isVisible())) {
        return null;
      }
      const state = await delivery.getAttribute("data-delivery-state");
      return state === "pending" || state === "degraded" ? state : null;
    },
    { timeoutMs: workflowTimeoutMs, message: "offline delivery did not show pending or degraded state" },
  );
  await bubble
    .getByText(
      deliveryState === "pending"
        ? "Waiting for a verified receipt"
        : "Delivery state could not be fully refreshed",
      { exact: true },
    )
    .waitFor();
  assert.equal(await bubble.getByText("Submitted to mailbox · Queued", { exact: true }).count(), 0);
  assert.equal(await bubble.locator('.message-delivery[data-delivery-state="verified"]').count(), 0);
  assert.equal(await bubble.getByText("Receipt verified", { exact: true }).count(), 0);
}

async function retryVisible(page, deliveryId, body) {
  const before = await activityItem(page, deliveryId);
  const bubble = page.locator(".message-bubble").filter({ hasText: body });
  await bubble.getByRole("button", { name: "Retry delivery", exact: true }).click();
  await pollUntil(
    async () => {
      const current = await activityItem(page, deliveryId);
      return current?.packetId === before?.packetId &&
        (current.localDelivery?.attemptCount ?? 0) > (before?.localDelivery?.attemptCount ?? 0)
        ? current
        : null;
    },
    { timeoutMs: workflowTimeoutMs, message: "product retry changed identity or made no attempt" },
  );
}

async function cancelVisible(page, deliveryId) {
  await page.getByRole("button", { name: "Open Network activity from Dock", exact: true }).click();
  const row = page.locator(".activity-item").filter({ hasText: deliveryId });
  await row.locator("summary").click();
  await row.getByRole("button", { name: "Cancel delivery", exact: true }).click();
  const group = row.getByRole("group", { name: "Cancel this delivery?", exact: true });
  await group.getByRole("button", { name: "Cancel delivery", exact: true }).click();
  const result = row.locator(".activity-action-result");
  await result.waitFor({ timeout: workflowTimeoutMs });
  await result
    .getByText("Local retries cancelled. No mailbox copy was queued.", { exact: true })
    .waitFor();
  assert.equal(await result.evaluate((element) => element.classList.contains("activity-action-error")), false);
}

async function assertCancelled(page, deliveryId, packetId) {
  await pollUntil(
    async () => {
      const item = await activityItem(page, deliveryId);
      return item?.packetId === packetId && item.state === "failed" &&
        item.localDelivery?.terminalAtMs !== null
        ? item
        : null;
    },
    { timeoutMs: workflowTimeoutMs, message: "cancelled delivery did not retain terminal state" },
  );
}

async function revokeDeviceVisible(page, deviceId, generation) {
  await page.getByRole("link", { name: "Devices", exact: true }).click();
  const target = `device:${deviceId}:${generation}`;
  const row = page.locator(
    `.devices-route .device-ledger button[data-focus-target=${JSON.stringify(target)}]`,
  );
  assert.equal(await row.count(), 1, "exact remote device ledger row is unavailable");
  await row.click();
  await page.getByRole("button", { name: "Revoke access", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Revoke device generation", exact: true });
  const shortDeviceId =
    deviceId.length <= 14 ? deviceId : `${deviceId.slice(0, 7)}…${deviceId.slice(-5)}`;
  await dialog
    .getByText(`Device ${shortDeviceId}, generation ${generation}`, { exact: true })
    .waitFor();
  await dialog.getByRole("button", { name: "Revoke this generation", exact: true }).click();
  const committedDialog = page.getByRole("dialog", {
    name: /^(Device authority revoked|Authority revoked; refresh needs attention)$/u,
  });
  const committedResult = committedDialog.getByRole("status");
  await committedResult
    .getByRole("heading", { name: /^(Device authority revoked|Authority revoked; refresh needs attention)$/u })
    .waitFor({ timeout: workflowTimeoutMs });
  await committedResult.getByRole("button", { name: "Close", exact: true }).click();
  await committedDialog.waitFor({ state: "detached", timeout: workflowTimeoutMs });
  await page.waitForFunction(
    (expectedFocusTarget) => {
      const activeElement = document.activeElement;
      const productRoots = document.querySelectorAll(".product-topbar, .hub-dock, .product-view");
      return (
        document.querySelector(".dialog-backdrop") === null &&
        document.querySelector('[aria-modal="true"]') === null &&
        document.body.inert === false &&
        [...productRoots].every((element) => element.inert === false) &&
        activeElement instanceof HTMLElement &&
        activeElement.dataset.focusTarget === expectedFocusTarget
      );
    },
    target,
    { timeout: workflowTimeoutMs },
  );
}

async function attemptRevokedAuthoring({
  page,
  recipientPage,
  peerAccountId,
  body,
  rejectionBaseline,
}) {
  const recovery = page.getByRole("heading", { name: "Account recovery required", exact: true });
  if (await recovery.isVisible().catch(() => false)) {
    assert.equal(await page.getByRole("textbox", { name: "Message draft", exact: true }).count(), 0);
    return "local_rejected";
  }
  await openConversation(page, peerAccountId);
  await page.getByRole("textbox", { name: "Message draft", exact: true }).fill(body);
  await page.getByRole("button", { name: "Send", exact: true }).click();
  return pollUntil(
    async () => {
      const localRejected = await recovery.isVisible().catch(() => false);
      return classifyFlow0RevokedAttempt({
        barrierDelivered: true,
        localRejected,
        baselineSenderAuthorityCount: rejectionBaseline,
        currentSenderAuthorityCount: await senderAuthorityRejectionCount(recipientPage),
        recipientBodyCount: 0,
        recipientPacketCount: 0,
        verifiedReceipt: false,
      });
    },
    {
      timeoutMs: receiptTimeoutMs,
      message: "revoked A2 attempt had no local or recipient authority rejection",
    },
  );
}

async function senderAuthorityRejectionCount(page) {
  const diagnostic = await oracle(page, "get_space_network_diagnostic");
  const records = diagnostic.friendPacketRejections;
  assert.ok(Array.isArray(records) && records.length <= 8);
  for (const record of records) {
    assert.deepEqual(Object.keys(record), ["failureFamily"]);
    assert.equal(typeof record.failureFamily, "string");
  }
  return records.filter((record) => record.failureFamily === "sender_authority").length;
}

async function waitForContact(page, accountId, state) {
  return pollUntil(
    async () => {
      const current = readyAccount(await snapshot(page));
      const contact = current.contacts.find((item) => item.accountId === accountId);
      return contact?.state === state ? contact : null;
    },
    { timeoutMs: receiptTimeoutMs, message: `contact did not reach ${state}` },
  );
}

async function snapshot(page) {
  return oracle(page, "get_app_snapshot");
}

async function conversation(page, peerAccountId) {
  return oracle(page, "get_conversation_page", { peerAccountId, beforeSeq: null });
}

async function activityItem(page, deliveryId) {
  const activity = await oracle(page, "get_recent_activity");
  return activity.items.find((item) => item.deliveryId === deliveryId) ?? null;
}

async function assertInitialAttempt(page, deliveryId, packetId) {
  await pollUntil(
    async () => {
      const item = await activityItem(page, deliveryId);
      return item?.packetId === packetId && (item.localDelivery?.attemptCount ?? 0) > 0
        ? item
        : null;
    },
    { timeoutMs: workflowTimeoutMs, message: "initial direct send attempt was not observed" },
  );
}

async function oracle(page, command, args = {}) {
  return page.evaluate(
    ({ name, payload }) => window.__TAURI_INTERNALS__.invoke(name, payload),
    { name: command, payload: args },
  );
}

function readyAccount(current) {
  assert.equal(current.account.state, "ready");
  return current.account;
}

function countBody(pageValue, body) {
  return pageValue.messages.filter((item) => item.text === body).length;
}

function countPacket(pageValue, packetId) {
  return pageValue.messages.filter((item) => item.packetId === packetId).length;
}

function summarizeMessage(message) {
  return {
    deliveryToken: token("delivery", message.deliveryId),
    packetToken: token("packet", message.packetId),
    exactlyOneArchiveEffect: true,
    initialSendAttemptObserved: true,
  };
}

function token(domain, value) {
  return createHmac("sha256", tokenKey)
    .update(domain)
    .update("\0")
    .update(value)
    .digest("hex")
    .slice(0, 16);
}

function rememberAccountSecrets(value) {
  const account = value.account;
  if (account === undefined || account === null) return;
  secrets.add(account.accountId);
  secrets.add(account.deviceId);
  for (const device of account.devices?.items ?? []) {
    secrets.add(device.deviceId);
    if (typeof device.irohEndpointId === "string") secrets.add(device.irohEndpointId);
  }
}

function mark(name) {
  evidence.phases.push({ name, status: "passed" });
}

function assertNoPageErrors() {
  const count = launchedApps.reduce((total, current) => total + current.pageErrors.length, 0);
  assert.equal(count, 0, "one or more WebView page errors were observed");
}

function errorCode(error) {
  if (typeof error === "object" && error !== null && typeof error.code === "string") {
    return error.code;
  }
  return "flow0_failed";
}

async function sha256File(file) {
  return createHash("sha256").update(await readFile(file)).digest("hex");
}
