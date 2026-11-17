// 0.0.2 multi-account checks (#156): one app, two accounts, and the proof that
// nothing of the inactive account survives in commands, UI or web storage.
// The lane is pending on integrate; every check probes `accounts_list` first.
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { access } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { assertBytesAbsentFromDirectory, waitForReload } from "./runtime/harness.mjs";
import { runtimeExecutable } from "./runtime/runtime-feature.mjs";
import { createCheckLog } from "./runtime/regression-checks.mjs";
import {
  createRegressionFixture,
  noticeLines,
  openProductRoute,
  pageTextWithoutSwitcher,
  webStorageText,
} from "./runtime/regression-fixture.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../..");
const executable = process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repository);
const log = createCheckLog("accounts");
await log.flush();
const harness = createRegressionFixture({
  prefix: "hub-regression-accounts-",
  executable,
  chromium,
  log,
});
const {
  wait, invoke, tryInvoke, snapshot, settle, createAccount, fixture, friend, createSpace,
  sendDm, dmTexts, pendingUnless, check,
} = harness;
const MULTI_LANE = "multiacct";

function marker(prefix) {
  return `${prefix}-${randomUUID().slice(0, 8)}`;
}
async function activeSlot(app) {
  const listed = await invoke(app, "accounts_list");
  const active = listed.accounts.filter((account) => account.active);
  assert.equal(active.length, 1, `accounts_list has ${active.length} active slots`);
  return active[0];
}
async function switchTo(app, slot) {
  await waitForReload(app, () => invoke(app, "accounts_switch", { slot, force: true }));
  await settle(app);
  const active = await activeSlot(app);
  assert.equal(active.slot, slot, "the switch landed on another slot");
  return active;
}
async function addAccount(app) {
  await waitForReload(app, () => invoke(app, "accounts_add"));
  return activeSlot(app);
}
async function openRoute(app, route) {
  await openProductRoute(app, route);
}
async function wholeDocument(app) {
  return app.page.locator("body").innerText();
}
async function chatSearchText(app, query) {
  await openRoute(app, "/messages");
  const field = app.page.locator('input[placeholder="Search chats"]').first();
  await field.waitFor();
  await field.fill(query);
  await app.page.waitForTimeout(250);
  const text = await wholeDocument(app);
  await field.fill("");
  return text;
}
async function paletteText(app, query) {
  await app.page.keyboard.press("Control+k");
  const palette = app.page.locator("[data-command-palette]").first();
  await palette.waitFor();
  const input = app.page.locator("#command-palette");
  await input.fill(query);
  await app.page.waitForTimeout(250);
  const text = await palette.innerText();
  await app.page.keyboard.press("Escape");
  return text;
}
async function bellText(app) {
  await app.page.locator("[data-inbox-bell]").first().click();
  await app.page.waitForTimeout(250);
  const text = await wholeDocument(app);
  await app.page.keyboard.press("Escape");
  return text;
}
/** Every account surface, with the switcher itself removed from the text. */
async function visibleSurfaces(app, query) {
  const texts = [];
  for (const route of ["/messages", "/spaces", "/home"]) {
    await openRoute(app, route);
    texts.push(await pageTextWithoutSwitcher(app));
  }
  await openRoute(app, "/messages");
  texts.push(await chatSearchText(app, query));
  await openRoute(app, "/messages");
  texts.push(await bellText(app));
  await openRoute(app, "/messages");
  texts.push(await paletteText(app, query));
  texts.push(await webStorageText(app));
  return texts.join("\n");
}
function assertAbsent(text, needles, where) {
  for (const needle of needles) {
    assert.equal(text.includes(needle), false, `${where} leaks ${needle}`);
  }
}

async function multiAccountSetup(f, { M: existingM = null } = {}) {
  const M = existingM ?? await f.start("a");
  const F = await f.start("b");
  const G = await f.start("c");
  const pMarker = marker("P");
  const qMarker = marker("Q");
  const p = await createAccount(M, `P-${pMarker}`);
  const fUser = await createAccount(F, `F-${pMarker}`);
  const gUser = await createAccount(G, `G-${qMarker}`);
  await friend(M, F);
  await sendDm(M, fUser.account.accountId, `dp-${pMarker}`);
  const pSpace = await createSpace(M, `SpaceP-${pMarker}`);
  await invoke(M, "scoped_send_message", {
    spaceId: pSpace.spaceId,
    channelId: pSpace.channelId,
    text: `spacep-${pMarker}`,
    replyTo: null,
    mentions: null,
  });

  const pSlot = (await activeSlot(M)).slot;
  await addAccount(M);
  const q = await createAccount(M, `Q-${qMarker}`);
  await friend(M, G);
  await sendDm(M, gUser.account.accountId, `dq-${qMarker}`);
  const qSpace = await createSpace(M, `SpaceQ-${qMarker}`);
  await invoke(M, "scoped_send_message", {
    spaceId: qSpace.spaceId,
    channelId: qSpace.channelId,
    text: `spaceq-${qMarker}`,
    replyTo: null,
    mentions: null,
  });
  const qSlot = (await activeSlot(M)).slot;
  assert.notEqual(pSlot, qSlot, "both accounts share one slot");
  return {
    M, F, G, p, q, fUser, gUser, pSlot, qSlot, pSpace, qSpace,
    pMarker, qMarker,
  };
}

// Fails if a switch leaves two active slots or a snapshot naming the wrong account.
await check("#156", "#156 switching shows the other account", async () => {
  const f = await fixture(["a", "b", "c"]);
  const M = await f.start("a");
  // Probe is read-only: accounts_list returns the slot list and changes nothing.
  await pendingUnless(M, "accounts_list", "#156", "switching shows the other account", MULTI_LANE);
  const setup = await multiAccountSetup(f, { M });
  const { pSlot, qSlot, p, q } = setup;

  const activeQ = await activeSlot(setup.M);
  assert.equal(activeQ.accountId, q.account.accountId, "the new account is not active");
  assert.equal((await snapshot(setup.M)).account.accountId, q.account.accountId);

  await switchTo(setup.M, pSlot);
  const onP = await snapshot(setup.M);
  assert.equal(onP.account.accountId, p.account.accountId, "the snapshot still names Q");
  assert.equal((await activeSlot(setup.M)).accountId, p.account.accountId);

  await switchTo(setup.M, qSlot);
  const onQ = await snapshot(setup.M);
  assert.equal(onQ.account.accountId, q.account.accountId, "the switch back did not name Q");
  return `slots=${pSlot.slice(0, 4)}/${qSlot.slice(0, 4)}; one active each time`;
});

// Fails if any marker of the inactive account appears on an active account surface.
await check("#156", "#156 no cross-account leak in the UI", async () => {
  const f = await fixture(["a", "b", "c"]);
  const M = await f.start("a");
  // Probe is read-only: accounts_list returns the slot list and changes nothing.
  await pendingUnless(M, "accounts_list", "#156", "no cross-account leak in the UI", MULTI_LANE);
  const setup = await multiAccountSetup(f, { M });
  const { pSlot, qSlot, p, q, pMarker, qMarker } = setup;
  await switchTo(setup.M, qSlot);
  assert.equal((await snapshot(setup.M)).account.accountId, q.account.accountId);

  const pNeedles = [
    `P-${pMarker}`, `dp-${pMarker}`, `SpaceP-${pMarker}`, `spacep-${pMarker}`,
  ];
  const qNeedles = [
    `Q-${qMarker}`, `dq-${qMarker}`, `SpaceQ-${qMarker}`, `spaceq-${qMarker}`,
  ];
  const onQ = await visibleSurfaces(setup.M, pNeedles[0]);
  assert.ok(qNeedles.some((needle) => onQ.includes(needle)),
    "Q's own markers are not on Q's UI; an empty surface cannot prove a leak");
  assertAbsent(onQ, pNeedles, "Q's UI");

  await switchTo(setup.M, pSlot);
  assert.equal((await snapshot(setup.M)).account.accountId, p.account.accountId);
  const onP = await visibleSurfaces(setup.M, qNeedles[0]);
  assert.ok(pNeedles.some((needle) => onP.includes(needle)),
    "P's own markers are not on P's UI; an empty surface cannot prove a leak");
  assertAbsent(onP, qNeedles, "P's UI");
  return "both directions clean: lists, search, palette, bell, Home, Spaces, storage";
});

// Fails if a command lists the inactive account's peers or opens its conversation.
await check("#156", "#156 commands answer for the active account only", async () => {
  const f = await fixture(["a", "b", "c"]);
  const M = await f.start("a");
  // Probe is read-only: accounts_list returns the slot list and changes nothing.
  await pendingUnless(M, "accounts_list", "#156", "commands answer for the active account only", MULTI_LANE);
  const setup = await multiAccountSetup(f, { M });
  const { qSlot, qMarker } = setup;
  await switchTo(setup.M, qSlot);

  const spaces = await invoke(setup.M, "scoped_list_spaces");
  assert.equal(spaces.spaces.length, 1, "Q sees another account's Spaces");
  assert.match(spaces.spaces[0].name, new RegExp(`SpaceQ-${qMarker}`, "u"));

  const summaries = await invoke(setup.M, "get_dm_summary_pages", {
    peerAccountIds: [setup.fUser.account.accountId, setup.gUser.account.accountId],
  });
  const gRow = summaries.find((row) => row.peerAccountId === setup.gUser.account.accountId);
  assert.ok(gRow?.page, "Q's own friend has no summary");
  assert.match(JSON.stringify(gRow.page), new RegExp(`dq-${qMarker}`, "u"));
  const fRow = summaries.find((row) => row.peerAccountId === setup.fUser.account.accountId);
  assert.ok(
    !fRow || fRow.page === null || (fRow.page.messages ?? []).length === 0,
    "Q's command answered with P's friend's conversation",
  );

  const foreign = await tryInvoke(setup.M, "get_conversation_page", {
    peerAccountId: setup.fUser.account.accountId,
    beforeSeq: null,
  });
  if (foreign.ok) {
    assert.equal((foreign.value.messages ?? []).length, 0,
      "Q's command read P's DM history");
    assert.equal(JSON.stringify(foreign.value).includes("dp-"), false,
      "Q's command leaked P's DM text");
  } else {
    assert.match(String(foreign.code ?? foreign.message), /not_friend|unknown|empty|lost/i,
      `unexpected foreign-conversation refusal ${foreign.code ?? foreign.message}`);
  }
  return `spaces=${spaces.spaces.map((space) => space.name).join(",")}; foreign page empty/refused`;
});

// Fails if a message for the inactive account is dropped or shows before its switch.
await check("#156", "#156 a message for the inactive account waits and arrives", async () => {
  const f = await fixture(["a", "b", "c"]);
  const logFile = path.join(f.clients[0].runtimeDir, "notifications.jsonl");
  const M = await f.start("a", { extraEnv: { HUB_E2E_NOTIFICATION_LOG: logFile } });
  // Probe is read-only: accounts_list returns the slot list and changes nothing.
  await pendingUnless(M, "accounts_list", "#156", "a message for the inactive account waits and arrives", MULTI_LANE);
  const setup = await multiAccountSetup(f, { M });
  const { qSlot, p, fUser } = setup;
  await switchTo(setup.M, qSlot);
  const text = marker("inactive");
  await sendDm(setup.F, p.account.accountId, text);
  await setup.F.page.waitForTimeout(3_000);

  const surfaces = await visibleSurfaces(setup.M, text);
  assert.equal(surfaces.includes(text), false, "the inactive account's message shows under Q");
  assert.equal((await wholeDocument(setup.M)).includes(text), false,
    "the inactive account's message text is in the document");
  const notices = await noticeLines(logFile);
  assert.equal(notices.some((line) => JSON.stringify(line).includes(text)), false,
    "the notification log carries an inactive account's text");

  await switchTo(setup.M, setup.pSlot);
  const texts = await wait(async () => {
    const values = await dmTexts(setup.M, fUser.account.accountId);
    return values.includes(text) ? values : null;
  }, "the waiting message did not arrive after the switch", 120_000);
  assert.equal(texts.filter((value) => value === text).length, 1,
    "the waiting message arrived more than once");
  return `waited under Q; once under P (${p.account.accountId.slice(0, 6)})`;
});

// Fails if a send crossing a switch vanishes or reaches the friend twice.
await check("#156", "#156 a switch during a send loses nothing", async () => {
  const f = await fixture(["a", "b", "c"]);
  const M = await f.start("a");
  // Probe is read-only: accounts_list returns the slot list and changes nothing.
  await pendingUnless(M, "accounts_list", "#156", "a switch during a send loses nothing", MULTI_LANE);
  const setup = await multiAccountSetup(f, { M });
  const { qSlot, fUser, pSlot: pSlotBefore } = setup;
  await switchTo(setup.M, pSlotBefore);
  const text = marker("during-switch");
  const sending = tryInvoke(setup.M, "send_direct_message", {
    peerAccountId: fUser.account.accountId,
    text,
    replyTo: null,
    requestId: null,
  });
  await switchTo(setup.M, qSlot);
  const outcome = await sending;
  await switchTo(setup.M, pSlotBefore);

  const texts = await dmTexts(setup.M, fUser.account.accountId);
  if (!texts.includes(text)) {
    const pending = await invoke(setup.M, "pending_sends_list").catch(() => []);
    assert.equal(JSON.stringify(pending).includes(text), true,
      `the message vanished after the switch (send=${outcome.ok ? "ok" : outcome.code})`);
  }
  const received = await wait(async () => {
    const values = await dmTexts(setup.F, (await snapshot(setup.M)).account.accountId);
    return values.includes(text) ? values : null;
  }, "the friend did not receive the message sent during the switch", 120_000);
  assert.equal(received.filter((value) => value === text).length, 1,
    "the friend received the message more than once");
  return `send=${outcome.ok ? "ok" : outcome.code}; archived or visibly waiting; received once`;
});

// Fails if removing Q also loses P's friend, DM or Space, or leaves Q's bytes behind.
await check("#156", "#156 removing an account leaves the other intact", async () => {
  const f = await fixture(["a", "b", "c"]);
  const M = await f.start("a");
  // Probe is read-only: accounts_list returns the slot list and changes nothing.
  await pendingUnless(M, "accounts_list", "#156", "removing an account leaves the other intact", MULTI_LANE);
  const setup = await multiAccountSetup(f, { M });
  const { qSlot, qMarker, fUser, pSpace } = setup;
  const active = await activeSlot(setup.M);
  assert.equal(active.slot, qSlot, "Q is not active for removal");
  const removed = await tryInvoke(setup.M, "accounts_remove", { slot: qSlot });
  if (!removed.ok && removed.code === "account_remove_unregister_failed") {
    await waitForReload(setup.M, () =>
      invoke(setup.M, "accounts_remove", { slot: qSlot, force: true }));
  } else if (!removed.ok && !/context|target|navigation|destroyed|closed/i.test(removed.message)) {
    assert.fail(`removing the active account was refused: ${removed.code ?? removed.message}`);
  }
  await wait(async () => (await tryInvoke(setup.M, "accounts_list")).ok,
    "the removal did not finish");
  await settle(setup.M);
  const listed = await invoke(setup.M, "accounts_list");
  assert.equal(listed.accounts.some((entry) => entry.slot === qSlot), false,
    "the removed slot is still listed");
  assert.equal(listed.accounts.length, 1, "removal left another slot");
  const onP = await snapshot(setup.M);
  assert.ok(onP.account.contacts.some(
    (item) => item.accountId === fUser.account.accountId && item.state === "accepted"),
    "P lost its friend");
  const texts = await dmTexts(setup.M, fUser.account.accountId);
  assert.match(texts.join("\n"), /dp-/u, "P lost its DM history");
  const spaces = await invoke(setup.M, "scoped_list_spaces");
  assert.ok(spaces.spaces.some((space) => space.spaceId === pSpace.spaceId),
    "P lost its Space");
  const slotDirectory = path.join(setup.M.client.dataDir, "accounts", qSlot);
  await assert.rejects(access(slotDirectory), (error) => error?.code === "ENOENT",
    "Q's slot directory survived the removal");
  await assertBytesAbsentFromDirectory(setup.M.client.dataDir, `dq-${qMarker}`);
  return `removed ${qSlot.slice(0, 4)}; P intact; slot dir gone`;
});

const summary = await log.finish();
console.log(`Accounts regression checks: ${summary.checks.length} recorded in ${summary.file}`);
process.exitCode = harness.exitCode;
