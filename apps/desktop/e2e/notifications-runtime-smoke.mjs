// Real release clients only. Fixture mutations use the same native commands as
// the UI; inbox assertions, decisions, navigation and the buddy return use DOM.
// No preview backend, injected inbox rows or notification-policy overrides.
// By default every client stays off-screen and never takes the owner's focus;
// reads then use the timeline's own mark-read command. `--foreground` summons
// windows to prove focused reads and in-view silence: run it only when asked.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { access, mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";
import { chromium } from "playwright-core";
import { readForegroundWindow } from "./runtime/foreground-state.mjs";
import { hashFileSha256 } from "./runtime/binary-provenance.mjs";
import { runtimeExecutable } from "./runtime/runtime-feature.mjs";
import {
  persistedInboxMatches,
  readPersistedInbox,
  smokeStepOutcome,
  parseNotificationSmokeArgs,
  gatingStepsPassed,
} from "./runtime/notification-smoke-state.mjs";
import {
  createRuntimeRoot,
  prepareRuntimeClients,
  launchDesktopClient,
  stopDesktopClient,
  removeRuntimeRoot,
  pollUntil,
  withTimeout,
} from "./runtime/harness.mjs";

const desktop = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repository = path.resolve(desktop, "../..");
const executable = process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repository);
assert.notEqual(
  process.env.HUB_E2E_NETWORK_MODE,
  "public",
  "this smoke permits local networking only",
);
const {
  run: requestedRun,
  pairedDeviceRead,
  foreground,
} = parseNotificationSmokeArgs(process.argv.slice(2));
const run = requestedRun ?? `run-${Date.now()}`;
assert.match(run, /^[a-z0-9-]+$/u);
const artifacts = path.join(repository, "target/desktop-notifications-runtime-smoke", run);
await mkdir(path.dirname(artifacts), { recursive: true });
await mkdir(artifacts, { recursive: false }); // Never overwrite another run's evidence.
await access(executable);
let owner = null;
let clients = [];
const apps = new Map(),
  secrets = new Set();
const trace = {
  run,
  startedAt: new Date().toISOString(),
  network: "local",
  foreground,
  executable,
  sourceRevision: execFileSync("git", ["rev-parse", "HEAD"], {
    cwd: repository,
    encoding: "utf8",
  }).trim(),
  binarySha256: await hashFileSha256(executable),
  smokeSha256: await hashFileSha256(fileURLToPath(import.meta.url)),
  clients: [],
  focusChecks: [],
  steps: [],
  fixtureRecovery: [],
  nativeNotices: {},
  blockedExternalRequests: [],
  cleanupErrors: [],
  closedClients: [],
};
let A,
  B,
  C,
  a,
  b,
  space,
  channel,
  friendReady = false,
  memberReady = false;
let setupFailure = null;
let currentStep = null;
const names = [
  "Friend request",
  "Join request",
  "Mention then read",
  "Reply to A",
  "Ordinary messages",
  "Backup buddy",
  "Restart",
  "Read on another device",
];
const timeout = 60_000;
// A missing notice is polled for; an extra or replayed one must arrive within this window.
const NOTICE_ABSENCE_MS = 3000;
function wait(operation, message, timeoutMs = timeout) {
  return pollUntil(operation, { timeoutMs, intervalMs: 150, message });
}
function clean(value) {
  let text = String(value);
  for (const secret of secrets) if (secret) text = text.replaceAll(secret, "[redacted bearer]");
  return text;
}
async function persist() {
  await writeFile(path.join(artifacts, "trace.json"), clean(JSON.stringify(trace, null, 2)) + "\n");
}
async function invoke(app, command, args = {}) {
  const result = await withTimeout(
    app.page.evaluate(
      async ({ command, args }) => {
        try {
          return { ok: true, value: await window.__TAURI_INTERNALS__.invoke(command, args) };
        } catch (error) {
          return { ok: false, error: JSON.parse(JSON.stringify(error)) };
        }
      },
      { command, args },
    ),
    timeout,
    `${command} timed out`,
  );
  if (result.ok) return result.value;
  throw new Error(`${command}: ${JSON.stringify(result.error)}`);
}
const snapshot = (app) => invoke(app, "get_app_snapshot");
const row = (app, kind, extra = "") =>
  app.page.locator(`[data-inbox-item][data-inbox-kind="${kind}"]${extra}`);
const attr = (value) => JSON.stringify(String(value));
function messageRow(app, kind, message) {
  return row(app, kind, `[data-inbox-message=${attr(message)}]`);
}
async function start(index) {
  const client = clients[index];
  const app = await launchDesktopClient({
    client,
    executable,
    chromium,
    background: !foreground,
    extraEnv: {
      HUB_E2E_NOTIFICATION_LOG: path.join(client.runtimeDir, "notices.jsonl"),
    },
  });
  apps.set(client.clientId, app);
  if (!foreground) assertBackground(`${app.label} start`);
  app.page.setDefaultTimeout(15_000);
  await app.page.context().route("**/*", (route) => {
    const url = new URL(route.request().url());
    if (
      ["tauri:", "asset:", "ipc:", "data:", "blob:"].includes(url.protocol) ||
      [
        "tauri.localhost",
        "asset.localhost",
        "ipc.localhost",
        "127.0.0.1",
        "localhost",
        "[::1]",
      ].includes(url.hostname)
    )
      return route.continue();
    trace.blockedExternalRequests.push(url.origin);
    return route.abort();
  });
  // The native updater is not intercepted by a browser route. Refuse an
  // unsuitable binary before creating/unlocking an account starts its timer.
  const updates = await invoke(app, "update_configuration");
  assert.equal(
    updates.configured,
    false,
    "build with e2e/runtime/tauri.local.json before running this local-only smoke",
  );
  assert.equal(updates.endpoint, "");
  trace.clients.push({
    client: client.clientId,
    launch: client.launches,
    pid: app.appPid,
    port: app.port,
    dataDir: client.dataDir,
    webviewDir: client.webviewDir,
    updaterDisabled: true,
  });
  return app;
}
async function preferences(app, locale) {
  await app.page.evaluate((locale) => {
    localStorage.setItem("hub.locale.v1", locale);
    localStorage.setItem(
      "hub.notifications.v1",
      JSON.stringify({
        version: 1,
        desktop: true,
        sounds: false,
        volume: 70,
        showContent: true,
        doNotDisturb: false,
        mutedSpaces: [],
        mutedChannels: [],
        mutedUntil: {},
      }),
    );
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
async function createAccount(app, name, locale) {
  await preferences(app, locale);
  const result = await invoke(app, "create_account");
  secrets.add(result.backupWords);
  const words = result.backupWords.trim().split(/\s+/u);
  result.backupWords = "";
  try {
    await invoke(app, "confirm_account_backup", {
      verificationWords: result.verificationPositions.map((index) => words[index]),
    });
  } finally {
    words.fill("");
  }
  await invoke(app, "update_profile", {
    displayName: name,
    about: "Runtime smoke fixture",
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
  await app.page.locator('[data-inbox-bell][data-inbox-ready="true"]').first().waitFor({ timeout });
  app.productReady = true;
  await settle(app);
  // The frontend's reveal shows the window only now, after launch.
  if (!foreground) assertBackground(`${app.label} ready`);
}
/** The inbox is idle: its bell and committed rows are unchanged across two samples. */
async function settle(app) {
  const account = (await snapshot(app)).account.accountId;
  let last = null;
  await pollUntil(
    async () => {
      const sample = JSON.stringify([await bell(app), await readPersistedInbox(app.page, account)]);
      const same = sample === last;
      last = sample;
      return same;
    },
    { timeoutMs: timeout, intervalMs: 500, message: `${app.label} inbox did not settle` },
  );
}
/** Default runs: one read-only native sample; a client owning the foreground stops the run. */
function assertBackground(label) {
  const sample = readForegroundWindow();
  const holder = [...apps.values()].find((app) => app.appPid === sample?.pid);
  const held = holder?.label ?? null;
  trace.focusChecks.push({ label, at: Date.now(), foreground: sample, owner: held });
  assert.ok(!holder, `${label}: ${held} took the owner's foreground`);
}
/** `--foreground` only: summons the window and proves it owns focus, as viewed reads need. */
async function focus(app) {
  if (!foreground) return;
  await invoke(app, "summon_main_window");
  const view = await wait(
    () =>
      app.page.evaluate(() => {
        const view = {
          focused: document.hasFocus(),
          visible: document.visibilityState === "visible",
        };
        return view.focused && view.visible ? view : false;
      }),
    `${app.label} did not focus its visible WebView`,
    10_000,
  );
  // One native sample after focus. Never spawn PowerShell/Add-Type in the poll.
  const sample = readForegroundWindow();
  const check = { client: app.client.clientId, at: Date.now(), foreground: sample, view };
  trace.focusChecks.push(check);
  assert.ok(
    !sample || sample.pid === app.appPid,
    `${app.label} did not own native focus: ${JSON.stringify(check)}`,
  );
}
async function stop(app) {
  await stopDesktopClient(app);
  trace.closedClients.push({
    client: app.client.clientId,
    launch: app.client.launches,
    pid: app.appPid,
  });
}

async function closeInbox(app) {
  if (await app.page.locator("[data-inbox-centre]").isVisible()) {
    await app.page.locator('[data-inbox-centre] [data-scope="dialog"][data-part="close"]').click();
    await app.page.locator("[data-inbox-centre]").waitFor({ state: "hidden" });
  }
}
async function openInbox(app) {
  if (!(await app.page.locator("[data-inbox-centre]").isVisible()))
    await app.page.locator("[data-inbox-bell]:visible").first().click();
  await app.page.locator("[data-inbox-centre]").waitFor();
}
async function bell(app) {
  const button = app.page.locator("[data-inbox-bell]").first();
  const count = Number(await button.getAttribute("data-inbox-count"));
  assert.ok(
    Number.isSafeInteger(count) && count >= 0,
    "bell hook must expose its real displayed count",
  );
  return count;
}
async function rows(app) {
  await openInbox(app);
  const scroller = app.page.locator(".inbox-scroll");
  const collected = new Map();
  // Read the real virtualized rows at every scroll position, never the store.
  for (let pass = 0; pass < 30; pass++) {
    const batch = await app.page.locator("[data-inbox-item]").evaluateAll((nodes) =>
      nodes.map((node) => ({
        id: node.dataset.inboxItem,
        kind: node.dataset.inboxKind,
        outcome: node.dataset.inboxOutcome,
        acknowledged: node.dataset.inboxAcknowledged,
        unread: node.hasAttribute("data-unread"),
        peer: node.dataset.inboxPeer ?? null,
        space: node.dataset.inboxSpace ?? null,
        channel: node.dataset.inboxChannel ?? null,
        message: node.dataset.inboxMessage ?? null,
        count: Number(node.dataset.inboxEventCount),
      })),
    );
    assert.equal(
      new Set(batch.map((item) => item.id)).size,
      batch.length,
      "duplicate rendered inbox ids",
    );
    for (const item of batch) collected.set(item.id, item);
    if (!(await scroller.count())) break;
    const done = await scroller.evaluate((node, pass) => {
      if (pass === 0 && node.scrollTop > 0) {
        node.scrollTop = 0;
        return false;
      }
      if (node.scrollTop + node.clientHeight >= node.scrollHeight - 1) return true;
      node.scrollTop += Math.max(100, node.clientHeight - 80);
      return false;
    }, pass);
    if (done) break;
    // The virtualizer renders the new position within two frames of the scroll. Bounded: a page
    // that produces no frames must fail the step, not hang the run with its clients alive.
    await withTimeout(
      app.page.evaluate(
        () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))),
      ),
      5_000,
      `${app.label} rendered no frame after scrolling the inbox`,
    );
  }
  if (await scroller.count())
    await scroller.evaluate((node) => {
      node.scrollTop = 0;
    });
  return [...collected.values()].sort((left, right) => left.id.localeCompare(right.id));
}
async function ui(app) {
  return { bell: await bell(app), rows: await rows(app) };
}
async function shot(app, name) {
  await delay(650);
  await app.page.screenshot({ path: path.join(artifacts, `${name}.png`) });
}
async function home(app) {
  await closeInbox(app);
  await app.page.locator('a[href="/home"]:visible').first().click();
  await app.page.locator('a[href="/home"][aria-current="page"]').first().waitFor();
}
async function openChannel(app) {
  // Read cursors require a genuinely focused conversation.
  await focus(app);
  await closeInbox(app);
  await app.page
    .locator(`[data-switcher-item=${attr(`space:${space.spaceId}`)}]`)
    .first()
    .click();
  await app.page.locator('[data-scope="portal"][data-part="shield"]').waitFor({ state: "hidden" });
  await delay(250);
  const href = `/spaces/${space.spaceId}/channels/${channel.channelId}`;
  await app.page
    .locator(`a[href=${attr(href)}]`)
    .first()
    .click();
  await app.page
    .locator(`a[href=${attr(href)}][aria-current="page"]`)
    .first()
    .waitFor();
  await focus(app);
}
async function notices(app) {
  try {
    return (await readFile(path.join(app.client.runtimeDir, "notices.jsonl"), "utf8"))
      .split(/\r?\n/u)
      .filter(Boolean)
      .map((line) => JSON.parse(line));
  } catch (error) {
    if (error.code === "ENOENT") return [];
    throw error;
  }
}
async function exactNotices(app, before, expected, label) {
  let missing = null;
  try {
    await wait(
      async () => (await notices(app)).length >= before + expected,
      `${label}: missing native notice`,
      15_000,
    );
  } catch (error) {
    if (error.name !== "PollDeadlineError") throw error;
    missing = clean(error.message);
  }
  await delay(NOTICE_ABSENCE_MS); // Include delayed work, not just the first arrival.
  const delta = (await notices(app)).slice(before);
  const check = {
    label,
    client: app.client.clientId,
    expected,
    actual: delta.length,
    passed: delta.length === expected,
    missing,
  };
  if (!currentStep) assert.equal(delta.length, expected, label);
  else {
    (currentStep.noticeChecks ??= []).push(check);
    if (!check.passed)
      (currentStep.failures ??= []).push(
        `${label}: expected ${expected} native notices, received ${delta.length}`,
      );
  }
  return delta;
}
async function eventQuietPeriod() {
  await delay(5200);
} // Keep the production 5/5s burst limit intact.
async function expectRow(app, kind, extra = "") {
  await openInbox(app);
  const found = row(app, kind, extra);
  await found.first().waitFor({ timeout });
  assert.equal(await found.count(), 1, `exactly one ${kind} row`);
  return found.first();
}
async function resolved(locator, outcome) {
  await wait(
    async () => (await locator.getAttribute("data-inbox-outcome")) === outcome,
    `row did not resolve as ${outcome}`,
  );
  assert.equal(await locator.getAttribute("data-unread"), null);
  const metadata = outcome === "read" ? ".inbox-meta time" : ".inbox-outcome";
  assert.ok(
    (await locator.locator(metadata).textContent())?.trim(),
    "resolved metadata is visibly rendered",
  );
  assert.equal(await locator.locator('[data-inbox-action="primary"]').count(), 0);
}
async function confirm(app) {
  await app.page.locator('[data-confirm-dialog] [data-confirm-action="confirm"]').click();
}
async function contactState(app, peer) {
  return (await snapshot(app)).account.contacts?.find((contact) => contact.accountId === peer)
    ?.state;
}
async function sendChannel(app, text, options = {}) {
  return invoke(app, "scoped_send_message", {
    spaceId: space.spaceId,
    channelId: channel.channelId,
    text,
    replyTo: null,
    ...options,
  });
}
async function messages(app) {
  return invoke(app, "scoped_channel_messages", {
    spaceId: space.spaceId,
    channelId: channel.channelId,
    before: null,
    limit: 50,
  });
}
async function delivered(app, operationId) {
  await wait(
    async () =>
      (await messages(app)).messages.some(
        (message) =>
          message.createOperationId === operationId && message.content.kind === "available",
      ),
    "real channel message did not arrive",
  );
}
async function cursorReached(app, operationId) {
  const item = (await messages(app)).messages.find(
    (message) => message.createOperationId === operationId,
  );
  if (!item) return false;
  const cursor = await invoke(app, "scoped_channel_read_marker", {
    spaceId: space.spaceId,
    channelId: channel.channelId,
  });
  const boundary =
    Number(item.createdAtMs).toString(16).padStart(16, "0") + item.createOperationId;
  return cursor !== null && cursor >= boundary;
}
/**
 * Reads up to a message: with `--foreground` by viewing its focused channel, else with the
 * mark-read command the timeline sends. Both advance the marker the inbox resolves rows by.
 */
async function readTo(app, operationId) {
  if (foreground) {
    await openChannel(app);
    await markReached(app, operationId);
    return;
  }
  await delivered(app, operationId);
  await invoke(app, "scoped_mark_channel_read", {
    spaceId: space.spaceId,
    channelId: channel.channelId,
    operationId,
  });
  await wait(() => cursorReached(app, operationId), "mark-read did not advance the cursor");
}
async function markReached(app, operationId) {
  const message = await wait(
    async () =>
      (await messages(app)).messages.find(
        (item) => item.createOperationId === operationId && item.content.kind === "available",
      ),
    "read target is unavailable",
  );
  const viewport = app.page.locator('[data-scope="timeline"][data-part="viewport"]').first();
  await viewport.waitFor();
  await viewport.evaluate((node) => {
    node.scrollTop = node.scrollHeight;
  });
  const rendered = app.page.locator(
    `[data-scope="message-row"][data-part="row"][data-key=${attr(message.messageId)}]`,
  );
  await rendered.waitFor({ timeout });
  await rendered.scrollIntoViewIfNeeded();
  await focus(app);
  await wait(
    () => cursorReached(app, operationId),
    "opening the channel did not advance the real read cursor",
  );
}
async function step(number, operation, available = true) {
  const record = {
    number,
    name: names[number - 1],
    ...smokeStepOutcome(number, available ? "running" : "blocked"),
    startedAt: new Date().toISOString(),
  };
  trace.steps.push(record);
  if (number === 8)
    record.expectedReason = "Sibling-device manual read markers are per-device by design";
  currentStep = record;
  const started = performance.now();
  if (!available) record.error = "required real fixture was not established";
  else
    try {
      Object.assign(record, await operation());
      Object.assign(
        record,
        smokeStepOutcome(number, record.failures?.length ? "failed" : "passed"),
      );
    } catch (error) {
      Object.assign(record, smokeStepOutcome(number, "failed"));
      record.error = clean(error.stack ?? error);
      if (error.runtimeStartup) record.runtimeStartup = error.runtimeStartup;
      if (apps.get("a") === A) await shot(A, `step-${number}-failure`).catch(() => {});
      for (const app of apps.values())
        if (app !== A && app.productReady)
          await shot(app, `step-${number}-failure-${app.client.clientId}`).catch(() => {});
    }
  record.durationMs = Math.round(performance.now() - started);
  currentStep = null;
  await persist();
  console.log(`${number}. ${record.name}: ${record.status} (${record.durationMs} ms)`);
  if (!foreground) assertBackground(`after step ${number}`);
}

try {
  owner = await createRuntimeRoot("hub-notifications-runtime-");
  clients = await prepareRuntimeClients(owner, ["a", "b", "c"]);
  A = await start(0);
  a = await createAccount(A, "Alice", "tr");
  B = await start(1);
  b = await createAccount(B, "Bob", "en");
  await home(A);
  await home(B);
  await focus(A);
  await settle(A);
  trace.accounts = { a: a.accountId, b: b.accountId };
  await step(1, async () => {
    const before = await bell(A),
      osA = (await notices(A)).length;
    await eventQuietPeriod();
    let ticket = (await snapshot(A)).account.friendInvite;
    if (!ticket) {
      await invoke(A, "prepare_friend_invite");
      ticket = await wait(
        async () => (await snapshot(A)).account.friendInvite,
        "A did not publish its friend invite",
      );
    }
    assert.equal(typeof ticket, "string");
    secrets.add(ticket);
    await invoke(B, "request_friend", { friendInvite: ticket, displayName: "Bob" });
    const pending = await expectRow(A, "friendRequest", `[data-inbox-peer=${attr(b.accountId)}]`);
    assert.equal(await bell(A), before + 1);
    const incoming = await exactNotices(A, osA, 1, "friend request");
    await shot(A, "step-1-request");
    const osB = (await notices(B)).length;
    await pending.locator('[data-inbox-action="primary"]').click();
    await confirm(A);
    await resolved(pending, "accepted");
    await wait(
      async () => (await contactState(B, a.accountId)) === "accepted",
      "B did not ingest acceptance",
    );
    await expectRow(B, "friendAccepted");
    const accepted = await exactNotices(B, osB, 1, "friend accepted");
    await shot(A, "step-1-accepted");
    return { before, after: await ui(A), incoming, accepted };
  });
  // A failed UI step stays failed. These real native fixture recoveries let
  // independent later cases still expose bugs instead of hiding behind it.
  if ((await contactState(A, b.accountId)) !== "accepted") {
    const pending = (await snapshot(A)).account.contacts.find(
      (contact) => contact.accountId === b.accountId && contact.canAccept,
    );
    if (pending?.requestId) {
      await invoke(A, "accept_contact", { requestId: pending.requestId });
      trace.fixtureRecovery.push({ afterStep: 1, action: "native accept for later fixtures" });
    }
  }
  await wait(
    async () =>
      (await contactState(A, b.accountId)) === "accepted" &&
      (await contactState(B, a.accountId)) === "accepted",
    "friend fixture unavailable",
  );
  friendReady = true;
  await step(2, async () => {
    await home(A);
    await home(B);
    space = await invoke(A, "scoped_create_space", { name: "Notifications runtime", joinPolicy: "approval" });
    channel = await invoke(A, "scoped_create_channel", {
      spaceId: space.spaceId,
      name: "general",
      access: { kind: "open" },
      channelType: "text",
    });
    await openChannel(A);
    await home(A);
    await invoke(A, "scoped_set_join_policy", { spaceId: space.spaceId, policy: "approval" });
    const link = await invoke(A, "scoped_create_join_link", {
      spaceId: space.spaceId,
      expiresInMs: null,
      maxUses: null,
      requiresApproval: true,
    });
    secrets.add(link.linkText);
    const before = await bell(A),
      osA = (await notices(A)).length;
    await eventQuietPeriod();
    await B.page.locator('[data-switcher-item="join"]').first().click();
    const joinDialog = B.page
      .getByRole("dialog")
      .filter({ has: B.page.locator('[data-scope="space-join"][data-part="fields"]') });
    await joinDialog.locator('[data-scope="space-join"] textarea').first().fill(link.linkText);
    await joinDialog.locator('button[type="submit"]').click({ timeout });
    await joinDialog.waitFor({ state: "hidden", timeout });
    await home(B);
    await focus(A);
    const pending = await expectRow(
      A,
      "joinRequest",
      `[data-inbox-space=${attr(space.spaceId)}][data-inbox-peer=${attr(b.accountId)}]`,
    );
    assert.equal(await bell(A), before + 1);
    const incoming = await exactNotices(A, osA, 1, "join request");
    await shot(A, "step-2-request");
    const osB = (await notices(B)).length;
    await pending.locator('[data-inbox-action="primary"]').click();
    await confirm(A);
    await resolved(pending, "accepted");
    await wait(
      async () =>
        (await invoke(B, "scoped_list_spaces")).spaces.some(
          (item) => item.spaceId === space.spaceId && item.isMember,
        ),
      "B was not admitted",
    );
    await expectRow(B, "joinApproved");
    const approved = await exactNotices(B, osB, 1, "join approved");
    await shot(A, "step-2-approved");
    return { before, after: await ui(A), incoming, approved };
  });
  if (space && channel) {
    const pending = await invoke(A, "scoped_pending_join_requests", { spaceId: space.spaceId });
    if (pending.requests.some((item) => item.requesterAccountId === b.accountId)) {
      await invoke(A, "scoped_approve_join_request", {
        spaceId: space.spaceId,
        requesterAccountId: b.accountId,
      });
      trace.fixtureRecovery.push({ afterStep: 2, action: "native approval for later fixtures" });
    }
    memberReady = await wait(
      async () =>
        (await invoke(B, "scoped_list_spaces")).spaces.some(
          (item) => item.spaceId === space.spaceId && item.isMember,
        ),
      "waiting for the approved fixture",
      10_000,
    ).catch((error) => {
      if (error.name === "PollDeadlineError") return false;
      throw error;
    });
    if (!memberReady) {
      const invite = await invoke(A, "scoped_create_invite_link", {
        spaceId: space.spaceId,
        targetAccountId: b.accountId,
      });
      secrets.add(invite.linkText);
      await invoke(B, "scoped_redeem_invite_link", { linkText: invite.linkText });
      await wait(
        async () =>
          (await invoke(B, "scoped_list_spaces")).spaces.some(
            (item) => item.spaceId === space.spaceId && item.isMember,
          ),
        "later channel fixture could not be established",
      );
      memberReady = true;
      trace.fixtureRecovery.push({
        afterStep: 2,
        action:
          "targeted native admission for independent channel cases; join UI step remains failed",
      });
    }
  }
  await step(
    3,
    async () => {
      await home(A);
      await focus(A);
      await eventQuietPeriod();
      const before = await bell(A),
        os = (await notices(A)).length;
      const sent = await sendChannel(B, "@Alice runtime mention", { mentions: [a.accountId] });
      await delivered(A, sent.operationId);
      const pending = await expectRow(
        A,
        "mention",
        `[data-inbox-message=${attr(sent.operationId)}]`,
      );
      assert.equal(await bell(A), before + 1);
      const incoming = await exactNotices(A, os, 1, "mention");
      await shot(A, "step-3-mention");
      await readTo(A, sent.operationId);
      await openInbox(A);
      await resolved(messageRow(A, "mention", sent.operationId), "read");
      assert.equal(await bell(A), before);
      await shot(A, "step-3-read-without-row-click");
      if (!foreground) return { before, after: await ui(A), incoming };
      await openChannel(A);
      const viewed = (await notices(A)).length,
        viewedCount = await bell(A);
      const silent = await sendChannel(B, "@Alice already in view", { mentions: [a.accountId] });
      await delivered(A, silent.operationId);
      await markReached(A, silent.operationId);
      await exactNotices(A, viewed, 0, "focused channel mention");
      assert.equal(await bell(A), viewedCount);
      return { before, after: await ui(A), incoming, focusedChannelNoticeCount: 0 };
    },
    memberReady,
  );
  await step(
    4,
    async () => {
      await home(A);
      await focus(A);
      await eventQuietPeriod();
      const own = await sendChannel(A, "Alice's reply target");
      await delivered(B, own.operationId);
      const before = await bell(A),
        os = (await notices(A)).length;
      const reply = await sendChannel(B, "Reply to Alice", { replyTo: own.operationId });
      await delivered(A, reply.operationId);
      const storedReply = (await messages(A)).messages.find(
        (item) => item.createOperationId === reply.operationId,
      );
      trace.replyFixture = { own, reply, reference: storedReply.replyTo };
      assert.equal(storedReply.replyTo?.targetOperationId, own.operationId);
      assert.equal(storedReply.replyTo?.authorAccountId, a.accountId);
      assert.equal(storedReply.replyTo?.mentionsReader, true);
      await expectRow(A, "reply", `[data-inbox-message=${attr(reply.operationId)}]`);
      assert.equal(await bell(A), before + 1);
      const incoming = await exactNotices(A, os, 1, "reply");
      await shot(A, "step-4-reply");
      return { replyTo: own.operationId, before, after: await ui(A), incoming };
    },
    memberReady,
  );
  await step(
    5,
    async () => {
      await home(A);
      await focus(A);
      await eventQuietPeriod();
      const before = await ui(A);
      await closeInbox(A);
      const os = (await notices(A)).length;
      const direct = await invoke(B, "send_direct_message", {
        peerAccountId: a.accountId,
        text: "Ordinary runtime DM",
        replyTo: null,
      });
      const post = await sendChannel(B, "Ordinary runtime channel post");
      await delivered(A, post.operationId);
      await wait(
        async () =>
          (
            await invoke(A, "get_conversation_page", {
              peerAccountId: b.accountId,
              beforeSeq: null,
            })
          ).messages.some((message) => message.deliveryId === direct.deliveryId),
        "real DM did not arrive",
      );
      const incoming = await exactNotices(A, os, 2, "ordinary DM and small-Space post");
      const after = await ui(A);
      assert.deepEqual(after, before, "ordinary messages must not add rows or change the bell");
      assert.equal(await row(A, "directMessage").count(), 0);
      assert.equal(await row(A, "channelMessage").count(), 0);
      await shot(A, "step-5-no-ordinary-rows");
      assert.ok(
        incoming.some((notice) => notice.body.includes("Ordinary runtime DM")),
        "show-content on: a captured notice carries the message text",
      );
      await A.page.evaluate(() => {
        const key = "hub.notifications.v1";
        const preferences = JSON.parse(localStorage.getItem(key));
        localStorage.setItem(key, JSON.stringify({ ...preferences, showContent: false }));
      });
      await A.page.reload(); // The preferences are read once, when the app loads.
      await ready(A);
      await eventQuietPeriod();
      const privateText = "Private runtime DM text",
        privateFrom = (await notices(A)).length;
      await invoke(B, "send_direct_message", {
        peerAccountId: a.accountId,
        text: privateText,
        replyTo: null,
      });
      const hidden = await exactNotices(A, privateFrom, 1, "show-content-off DM");
      assert.ok(
        hidden.every((notice) => !`${notice.title}\n${notice.body}`.includes(privateText)),
        "show-content off: a captured notice carries the message text",
      );
      if (!foreground) return { before, after, incoming, showContentOffNotices: hidden.length };
      await closeInbox(A);
      await A.page.locator('a[href="/people"]:visible').first().click();
      await A.page
        .locator(`[data-scope="person-row"][data-contact-account-id=${attr(b.accountId)}]`)
        .first()
        .click();
      await focus(A);
      const viewed = (await notices(A)).length;
      const inView = await invoke(B, "send_direct_message", {
        peerAccountId: a.accountId,
        text: "DM already in view",
        replyTo: null,
      });
      await wait(
        async () =>
          (
            await invoke(A, "get_conversation_page", {
              peerAccountId: b.accountId,
              beforeSeq: null,
            })
          ).messages.some((message) => message.deliveryId === inView.deliveryId),
        "focused DM did not arrive",
      );
      await exactNotices(A, viewed, 0, "focused DM");
      assert.equal(await bell(A), before.bell);
      return {
        before,
        after,
        incoming,
        showContentOffNotices: hidden.length,
        focusedDirectNoticeCount: 0,
      };
    },
    memberReady && friendReady,
  );
  await step(
    6,
    async () => {
      await home(A);
      await focus(A);
      await eventQuietPeriod();
      const before = await bell(A),
        os = (await notices(A)).length;
      await invoke(B, "set_backup_friends_enabled", { enabled: true });
      await invoke(B, "set_backup_buddies", {
        accountId: b.accountId,
        peerAccountIds: [a.accountId],
        trusted: true,
        rootPassword: null,
      });
      const picked = await expectRow(A, "buddyPicked", `[data-inbox-peer=${attr(b.accountId)}]`);
      assert.equal(await bell(A), before + 1);
      const incoming = await exactNotices(A, os, 1, "buddy picked");
      await shot(A, "step-6-picked");
      await closeInbox(A);
      await A.page.locator('a[href="/people"]:visible').first().click();
      const person = A.page
        .locator(`[data-scope="person-row"][data-contact-account-id=${attr(b.accountId)}]`)
        .first();
      await person.focus();
      await person.press("Space");
      const profile = A.page.locator(
        `[data-scope="person-card"][data-contact-account-id=${attr(b.accountId)}]`,
      );
      const note = profile.locator("[data-backup-buddy-note]");
      await note.waitFor({ timeout });
      assert.ok((await note.textContent()).toLocaleLowerCase("tr").includes("sen de ekle"));
      assert.equal(
        await note
          .locator("em")
          .first()
          .evaluate((element) => getComputedStyle(element).fontStyle),
        "italic",
      );
      await shot(A, "step-6-italic-profile-note");
      await note.locator("[data-backup-buddy-add-back]").click();
      await A.page.locator("[data-backup-buddy-flow] [data-backup-buddy-action]").click();
      await confirm(A);
      await wait(
        async () =>
          (await invoke(A, "account_backup_status")).buddies.some(
            (item) => item.accountId === b.accountId && item.trusted,
          ),
        "A did not add B back",
      );
      await A.page.keyboard.press("Escape");
      await openInbox(A);
      await resolved(row(A, "buddyPicked", `[data-inbox-peer=${attr(b.accountId)}]`), "added");
      await shot(A, "step-6-added-back");
      return { before, after: await ui(A), incoming, profileNoteItalic: true };
    },
    friendReady,
  );
  await step(7, async () => {
    await home(A);
    const before = await ui(A),
      os = (await notices(A)).length;
    currentStep.before = before;
    if (memberReady)
      currentStep.cursorBefore = await invoke(A, "scoped_channel_read_marker", {
        spaceId: space.spaceId,
        channelId: channel.channelId,
      });
    await wait(
      async () => persistedInboxMatches(await readPersistedInbox(A.page, a.accountId), before),
      "inbox UI state was not committed to IndexedDB before restart",
    );
    trace.aPageErrors = [...(trace.aPageErrors ?? []), ...A.pageErrors.map(clean)];
    trace.nativeNotices.a = await notices(A);
    await stop(A);
    apps.delete("a");
    A = await start(0);
    await ready(A);
    // The absence window also lets late startup work land before the rows are compared.
    await exactNotices(A, os, 0, "restart replay");
    const after = await ui(A);
    currentStep.after = after;
    if (memberReady)
      currentStep.cursorAfter = await invoke(A, "scoped_channel_read_marker", {
        spaceId: space.spaceId,
        channelId: channel.channelId,
      });
    assert.deepEqual(after, before, "restart changed persisted rows, read states or bell count");
    await shot(A, "step-7-restarted");
    return { before, after, replayedNativeNotices: 0 };
  });
  trace.gatingPageErrors = Object.fromEntries(
    [...apps.values()].map((app) => [
      app.client.clientId,
      [...(trace[`${app.client.clientId}PageErrors`] ?? []), ...app.pageErrors.map(clean)],
    ]),
  );
  if (pairedDeviceRead) {
    await step(
      8,
      async () => {
        C = await start(2);
        await preferences(C, "en");
        await home(A);
        const pairing = await invoke(C, "start_device_pairing");
        let code = pairing.account.pairing.pairing_code;
        secrets.add(code);
        try {
          await invoke(A, "approve_pairing", { pairingCode: code });
        } finally {
          code = "";
        }
        await wait(
          async () => (await snapshot(C)).account.state === "ready",
          "C pairing did not complete",
          120_000,
        );
        await C.page.reload();
        await ready(C);
        const paired = (await snapshot(C)).account;
        assert.equal(paired.accountId, a.accountId);
        trace.pairedDevice = paired.devices.items.find((device) => device.isLocal)?.deviceId;
        await wait(
          async () =>
            (await invoke(C, "scoped_list_spaces")).spaces.some(
              (item) => item.spaceId === space.spaceId && item.isMember,
            ),
          "paired C did not receive A's Space",
          90_000,
        );
        await home(C);
        await home(A);
        await focus(A);
        await eventQuietPeriod();
        const before = await bell(A),
          os = (await notices(A)).length;
        const sent = await sendChannel(B, "@Alice read on the paired device", {
          mentions: [a.accountId],
        });
        currentStep.message = sent.operationId;
        currentStep.bellBefore = before;
        await delivered(A, sent.operationId);
        await expectRow(A, "mention", `[data-inbox-message=${attr(sent.operationId)}]`);
        assert.equal(await bell(A), before + 1);
        await exactNotices(A, os, 1, "paired-device mention");
        await shot(A, "step-8-before-read-on-c");
        currentStep.before = await ui(A);
        try {
          await readTo(C, sent.operationId);
          await shot(C, "step-8-c-read");
          await openInbox(A);
          // Observe the original requirement honestly; a per-device pending row
          // is an observed failure, but this opt-in step never gates steps 1-7.
          await resolved(messageRow(A, "mention", sent.operationId), "read");
        } finally {
          trace.crossDeviceCursors = {
            a: await invoke(A, "scoped_channel_read_marker", {
              spaceId: space.spaceId,
              channelId: channel.channelId,
            }),
            c: await invoke(C, "scoped_channel_read_marker", {
              spaceId: space.spaceId,
              channelId: channel.channelId,
            }),
          };
          currentStep.after = await ui(A);
        }
        assert.equal(await bell(A), before);
        await shot(A, "step-8-observed-on-a");
        return { pairedAccountId: paired.accountId, before, after: await ui(A) };
      },
      memberReady && apps.get("a") === A,
    );
  } else
    trace.steps.push({
      number: 8,
      name: names[7],
      status: "skipped",
      durationMs: 0,
      reason: "Use --paired-device-read to open the informational third client",
    });
} catch (error) {
  setupFailure = clean(error.stack ?? error);
  trace.setupFailure = setupFailure;
} finally {
  for (let number = trace.steps.length + 1; number <= 8; number++)
    trace.steps.push({
      number,
      name: names[number - 1],
      ...(number === 8 && !pairedDeviceRead
        ? { status: "skipped" }
        : smokeStepOutcome(number, "blocked")),
      durationMs: 0,
      error: "earlier fixture setup failed",
    });
  for (const app of apps.values()) {
    trace.nativeNotices[app.client.clientId] = await notices(app).catch((error) => ({
      error: clean(error),
    }));
    trace[`${app.client.clientId}PageErrors`] = [
      ...(trace[`${app.client.clientId}PageErrors`] ?? []),
      ...app.pageErrors.map(clean),
    ];
    try {
      await stop(app);
    } catch (error) {
      trace.cleanupErrors.push(clean(error));
    }
  }
  try {
    if (owner) await removeRuntimeRoot(owner);
  } catch (error) {
    trace.cleanupErrors.push(clean(error));
  }
  trace.finishedAt = new Date().toISOString();
  trace.passed =
    !setupFailure &&
    gatingStepsPassed(trace.steps) &&
    !trace.cleanupErrors.length &&
    !trace.blockedExternalRequests.length &&
    !Object.values(trace.gatingPageErrors ?? {}).some((errors) => errors.length);
  await persist();
  secrets.clear();
}
console.log(`Notifications runtime ${trace.passed ? "passed" : "FAILED"}; evidence: ${artifacts}`);
if (!trace.passed) process.exitCode = 1;
