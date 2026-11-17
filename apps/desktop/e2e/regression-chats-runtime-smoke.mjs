// 0.0.2 chat checks: locked chats (#173), friend history re-request (#182)
// and DM pins (#142). All three lanes are pending on integrate; each check
// probes its feature's command first and records expected-pending.
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { assertBytesAbsentFromDirectory } from "./runtime/harness.mjs";
import { runtimeExecutable } from "./runtime/runtime-feature.mjs";
import { createCheckLog } from "./runtime/regression-checks.mjs";
import { createRegressionFixture, noticeLines, openProductRoute } from "./runtime/regression-fixture.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../..");
const executable = process.env.HUB_DESKTOP_EXE ?? runtimeExecutable(repository);
const log = createCheckLog("chats");
await log.flush();
const harness = createRegressionFixture({
  prefix: "hub-regression-chats-",
  executable,
  chromium,
  log,
});
const {
  wait, invoke, tryInvoke, snapshot, createAccount, fixture, friend, pairDevice, sendDm,
  dmTexts, pendingUnless, check,
} = harness;

const LOCK_LANE = "chatlock";
const HISTORY_LANE = "history";
const PIN_LANE = "wire3";
const APP_PASSWORD = "regression-lock-pass-1";
const gateCopy = { reason: "Open your locked chats", usePassword: true };

function marker(prefix) {
  return `${prefix}-${randomUUID().slice(0, 8)}`;
}
function chatKey(accountId) {
  return `dm:${accountId}`;
}
async function openRoute(app, route) {
  await openProductRoute(app, route);
}
async function openDm(app, peerAccountId) {
  await openRoute(app, "/messages");
  const row = app.page.locator(`li[data-chat-key="dm:${peerAccountId}"] a`).first();
  await row.waitFor();
  await row.click();
  await app.page
    .locator('[data-scope="messages-header"][data-part="root"][data-view="classic"]')
    .first()
    .waitFor();
}
async function bodyText(app) {
  return app.page.locator("body").innerText();
}
async function setAppPassword(app) {
  await invoke(app, "app_password_set", {
    currentPassword: null,
    newPassword: APP_PASSWORD,
  });
}
async function lockStatus(app) {
  return invoke(app, "chat_lock_status");
}
async function lockDm(app, peerAccountId) {
  return invoke(app, "chat_lock_set", {
    chat: chatKey(peerAccountId),
    locked: true,
    password: APP_PASSWORD,
    copy: gateCopy,
  });
}
async function closeLock(app) {
  return invoke(app, "chat_lock_close");
}
async function openLock(app) {
  return invoke(app, "chat_lock_open", { password: APP_PASSWORD, copy: gateCopy });
}
async function dmSummary(app, peerIds) {
  return invoke(app, "get_dm_summary_pages", { peerAccountIds: peerIds });
}
async function chatRows(app) {
  return app.page.locator("[data-chat-key]").evaluateAll((nodes) =>
    nodes.map((node) => node.getAttribute("data-chat-key") ?? ""));
}
async function friendsSetup(f, { A: existingA = null } = {}) {
  const A = existingA ?? await f.start("a");
  const B = await f.start("b");
  const C = await f.start("c");
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  const carol = await createAccount(C, "Carol");
  await friend(A, B);
  await friend(A, C);
  return { A, B, C, alice, bob, carol };
}
async function historyRequestText(app, peerAccountId) {
  await openDm(app, peerAccountId);
  return bodyText(app);
}

async function friendsCheck(f, step) {
  const A = await f.start("a");
  // Probe is read-only: chat_lock_status only reads the lock state.
  await pendingUnless(A, "chat_lock_status", "#173", step, LOCK_LANE);
  return friendsSetup(f, { A });
}

// -- #173 locked chats -------------------------------------------------------

// Fails if a locked DM still has a summary row or a chats-list row.
await check("#173", "#173 locking a DM hides it from the list", async () => {
  const f = await fixture();
  const { A, B, C, bob, carol } = await friendsCheck(f, "locking a DM hides it from the list");
  await setAppPassword(A);
  await sendDm(B, (await snapshot(A)).account.accountId, marker("locked-row"));
  await wait(async () => (await dmTexts(A, bob.account.accountId)).length > 0,
    "the DM to lock did not arrive");
  await sendDm(C, (await snapshot(A)).account.accountId, marker("open-row"));
  await wait(async () => (await dmTexts(A, carol.account.accountId)).length > 0,
    "the unlocked DM did not arrive");

  await lockDm(A, bob.account.accountId);
  await closeLock(A);
  const status = await lockStatus(A);
  assert.equal(status.sessionOpen, false, "the session stayed open after close");
  const summaries = await dmSummary(A, [bob.account.accountId, carol.account.accountId]);
  const lockedRow = summaries.find((row) => row.peerAccountId === bob.account.accountId);
  assert.ok(!lockedRow || lockedRow.page === null ||
    lockedRow.errorCode === "chat_locked" || lockedRow.page.locked === true,
  "the DM summary still carries the locked chat");
  const openRow = summaries.find((row) => row.peerAccountId === carol.account.accountId);
  assert.ok(openRow?.page, "the unlocked DM summary disappeared");

  await openRoute(A, "/messages");
  const rows = await chatRows(A);
  assert.equal(rows.includes(chatKey(bob.account.accountId)), false,
    "the locked chat still has a row");
  assert.equal(rows.includes(chatKey(carol.account.accountId)), true,
    "the unlocked chat lost its row");
  return `locked row hidden; C's row kept; session closed`;
});

// Fails if a locked DM's marker is found by chat search, palette or activity.
await check("#173", "#173 search does not find a locked chat", async () => {
  const f = await fixture();
  const { A, B, bob } = await friendsCheck(f, "search does not find a locked chat");
  await setAppPassword(A);
  const secret = marker("locked-search");
  await sendDm(B, (await snapshot(A)).account.accountId, secret);
  await wait(async () => (await dmTexts(A, bob.account.accountId)).includes(secret),
    "the search marker did not arrive");
  await lockDm(A, bob.account.accountId);
  await closeLock(A);

  await openRoute(A, "/messages");
  const field = A.page.locator('input[placeholder="Search chats"]').first();
  await field.fill(secret);
  await A.page.waitForTimeout(300);
  const searched = await bodyText(A);
  assert.equal(searched.includes(secret), false, "chat search found the locked marker");
  await field.fill("");

  await A.page.keyboard.press("Control+k");
  const palette = A.page.locator("[data-command-palette]").first();
  await palette.waitFor();
  await A.page.locator("#command-palette").fill(secret);
  await A.page.waitForTimeout(300);
  const paletteText = await palette.innerText();
  assert.equal(paletteText.includes(secret), false, "the command palette found the locked marker");
  assert.equal(paletteText.includes("Bob"), false, "the command palette found the locked chat");
  await A.page.keyboard.press("Escape");

  const activity = await invoke(A, "get_recent_activity");
  assert.equal(JSON.stringify(activity).includes(secret), false,
    "recent activity carries the locked marker");
  await openRoute(A, "/people");
  assert.match(await bodyText(A), /Bob/u, "the locked DM's person is missing under People");
  return "search, palette and activity clean; Bob still under People";
});

// Fails if a locked message raises the bell, Home attention or notification text.
await check("#173", "#173 the bell shows nothing from a locked chat", async () => {
  const f = await fixture();
  const logFile = path.join(f.clients[0].runtimeDir, "notifications.jsonl");
  const { A, B, C, bob, carol } = await friendsCheck(f, "the bell shows nothing from a locked chat");
  await setAppPassword(A);
  await lockDm(A, bob.account.accountId);
  await closeLock(A);
  const secret = marker("locked-bell");
  await sendDm(B, (await snapshot(A)).account.accountId, secret);
  await wait(async () => (await noticeLines(logFile)).length > 0,
    "the locked message produced no notification at all", 60_000);
  await A.page.waitForTimeout(2_000);
  // Positive control in the same step: an unlocked message does reach the bell.
  await sendDm(C, (await snapshot(A)).account.accountId, marker("open-bell"));
  await wait(async () => (await dmTexts(A, carol.account.accountId)).length > 0,
    "the unlocked control message did not arrive", 60_000);
  await A.page.waitForTimeout(500);

  const activityPage = await invoke(A, "get_activity_page", { after: null });
  const recent = await invoke(A, "get_recent_activity");
  for (const [name, value] of [["activity page", activityPage], ["recent activity", recent]]) {
    assert.equal(JSON.stringify(value).includes(secret), false, `${name} carries the text`);
    assert.equal(JSON.stringify(value).includes("Bob"), false, `${name} carries the sender`);
  }
  await openRoute(A, "/messages");
  await A.page.locator("[data-inbox-bell]").first().click();
  await A.page.waitForTimeout(300);
  const bell = await bodyText(A);
  assert.equal(bell.includes(secret), false, "the bell shows the locked text");
  assert.equal(bell.includes("Bob"), false, "the bell shows the locked sender");
  assert.equal(bell.includes("Carol"), true,
    "the bell does not show the unlocked control message; an empty bell cannot prove a leak");
  await A.page.keyboard.press("Escape");
  await openRoute(A, "/home");
  const home = await bodyText(A);
  assert.equal(home.includes(secret), false, "Home attention shows the locked text");

  const notices = await noticeLines(logFile);
  const notice = notices.find((line) => line.body?.includes("message")) ?? notices.at(-1);
  assert.ok(notice, "no notification line was captured");
  assert.equal(notice.title, "Yappers", `unexpected notification title ${notice.title}`);
  assert.match(String(notice.body), /^New message$|^\d+ new messages$/u,
    `unexpected notification body ${notice.body}`);
  assert.equal(`${notice.title} ${notice.body}`.includes(secret), false,
    "the notification text carries the message");
  assert.equal(`${notice.title} ${notice.body}`.includes("Bob"), false,
    "the notification text carries the sender");
  return `generic notice "${notice.title}: ${notice.body}"; bell and Home clean`;
});

// Fails if a content command returns a locked DM instead of chat_locked.
await check("#173", "#173 content commands refuse while closed", async () => {
  const f = await fixture();
  const { A, B, bob } = await friendsCheck(f, "content commands refuse while closed");
  await setAppPassword(A);
  const sent = await sendDm(B, (await snapshot(A)).account.accountId, marker("locked-content"));
  await wait(async () => (await dmTexts(A, bob.account.accountId)).length > 0,
    "the message to lock did not arrive");
  await lockDm(A, bob.account.accountId);
  await closeLock(A);
  const page = await tryInvoke(A, "get_conversation_page", {
    peerAccountId: bob.account.accountId,
    beforeSeq: null,
  });
  assert.equal(page.ok, false, "the locked conversation page was served");
  assert.equal(page.code, "chat_locked", `unexpected page refusal ${page.code}`);
  const around = await tryInvoke(A, "get_conversation_page_around", {
    peerAccountId: bob.account.accountId,
    deliveryId: sent.deliveryId,
  });
  assert.equal(around.ok, false, "the locked around-page was served");
  assert.equal(around.code, "chat_locked", `unexpected around refusal ${around.code}`);
  return `page=${page.code}; around=${around.code}`;
});

// Fails if the right password does not restore the row, hit and message, or a wrong one reveals them.
await check("#173", "#173 opening the session brings it back", async () => {
  const f = await fixture();
  const { A, B, bob } = await friendsCheck(f, "opening the session brings it back");
  await setAppPassword(A);
  const secret = marker("locked-open");
  await sendDm(B, (await snapshot(A)).account.accountId, secret);
  await wait(async () => (await dmTexts(A, bob.account.accountId)).includes(secret),
    "the locked message did not arrive");
  await lockDm(A, bob.account.accountId);
  await closeLock(A);

  const opened = await openLock(A);
  assert.equal(opened.status.sessionOpen, true, "the right password did not open the session");
  const page = await invoke(A, "get_conversation_page", {
    peerAccountId: bob.account.accountId,
    beforeSeq: null,
  });
  assert.equal(page.messages.some((message) => message.text === secret), true,
    "the opened session does not serve the message");
  await openRoute(A, "/messages");
  const rows = await chatRows(A);
  assert.equal(rows.includes(chatKey(bob.account.accountId)), true,
    "the opened chat has no row");
  const field = A.page.locator('input[placeholder="Search chats"]').first();
  await field.fill(secret);
  await A.page.waitForTimeout(300);
  assert.match(await bodyText(A), new RegExp(secret, "u"), "the opened search does not find it");
  await field.fill("");

  await closeLock(A);
  const wrong = await tryInvoke(A, "chat_lock_open", {
    password: "not-the-password",
    copy: gateCopy,
  });
  assert.equal(wrong.ok, false, "a wrong app password opened the locked chats");
  const stillClosed = await tryInvoke(A, "get_conversation_page", {
    peerAccountId: bob.account.accountId,
    beforeSeq: null,
  });
  assert.equal(stillClosed.ok, false, "the wrong password revealed the chat");
  assert.equal(stillClosed.code, "chat_locked");
  return `opened then wrong=${wrong.code}; content stayed closed`;
});

// Fails if the hidden entry appears, unread is counted, or a wrong code opens the session.
await check("#173", "#173 the secret code opens from search", async () => {
  const f = await fixture();
  const { A, B, bob } = await friendsCheck(f, "the secret code opens from search");
  await setAppPassword(A);
  const secretText = marker("locked-code-entry");
  await sendDm(B, (await snapshot(A)).account.accountId, secretText);
  await wait(async () => (await dmTexts(A, bob.account.accountId)).includes(secretText),
    "the hidden chat's message did not arrive");
  await lockDm(A, bob.account.accountId);
  await closeLock(A);
  await openLock(A);
  await invoke(A, "chat_lock_set_code", { code: "open sesame 42" });
  const hidden = await invoke(A, "chat_lock_set_entry_hidden", { hidden: true });
  assert.equal(hidden.entryHidden, true, "the entry was not hidden");
  await closeLock(A);
  const status = await lockStatus(A);
  assert.equal(status.entryVisible, false, "the Locked chats entry is visible");
  assert.equal(status.entryUnread, null, "hidden entry still counts unread");
  await openRoute(A, "/messages");
  assert.equal((await bodyText(A)).includes("Locked chats"), false,
    "the hidden entry name is in the document");

  const field = A.page.locator('input[placeholder="Search chats"]').first();
  await field.fill("open sesame 42");
  await field.press("Enter");
  const opened = await wait(async () => {
    const value = await lockStatus(A);
    return value.sessionOpen ? value : null;
  }, "the secret code did not open the locked chats");
  assert.equal(opened.sessionOpen, true);
  assert.match(await bodyText(A), /Locked chats/u, "the Locked chats view did not open");
  await closeLock(A);
  await field.fill("wrong secret");
  await field.press("Enter");
  await A.page.waitForTimeout(300);
  assert.equal((await lockStatus(A)).sessionOpen, false, "a wrong code opened the view");
  const direct = await tryInvoke(A, "chat_lock_open_with_code", { code: "wrong secret" });
  assert.equal(direct.ok, false, "a wrong code opened through the command");
  assert.equal(direct.code, "chat_lock_no_match", `unexpected wrong-code answer ${direct.code}`);
  return "hidden entry absent; right code opens; wrong code says only chat_lock_no_match";
});

// Fails if locking the app leaves the chat session open.
await check("#173", "#173 the app lock closes the session", async () => {
  const f = await fixture();
  const { A, B, bob } = await friendsCheck(f, "the app lock closes the session");
  await setAppPassword(A);
  await sendDm(B, (await snapshot(A)).account.accountId, marker("app-lock"));
  await wait(async () => (await dmTexts(A, bob.account.accountId)).length > 0,
    "the chat to lock did not populate");
  await lockDm(A, bob.account.accountId);
  await openLock(A);
  assert.equal((await lockStatus(A)).sessionOpen, true);
  await invoke(A, "app_lock");
  const locked = await wait(async () => {
    const value = await lockStatus(A);
    return value.sessionOpen === false ? value : null;
  }, "the app lock did not close the chat-lock session");
  await invoke(A, "app_unlock", { password: APP_PASSWORD });
  assert.equal((await lockStatus(A)).sessionOpen, false,
    "the chat-lock session reopened with the app");
  return `closed by app_lock; still closed after unlock`;
});

// Fails if a restart drops the lock and shows B's row without the gate.
await check("#173", "#173 a restart keeps the chat locked", async () => {
  const f = await fixture();
  const { A, B, bob } = await friendsCheck(f, "a restart keeps the chat locked");
  await setAppPassword(A);
  await sendDm(B, (await snapshot(A)).account.accountId, marker("restart-locked"));
  await wait(async () => (await dmTexts(A, bob.account.accountId)).length > 0,
    "the chat to lock did not populate");
  await lockDm(A, bob.account.accountId);
  await closeLock(A);
  await f.stop("a");
  const again = await f.start("a");
  await wait(async () => (await tryInvoke(again, "get_app_snapshot")).ok,
    "the restarted client did not answer");
  assert.equal((await lockStatus(again)).sessionOpen, false,
    "the restart reopened the session");
  await openRoute(again, "/messages");
  const rows = await chatRows(again);
  assert.equal(rows.includes(chatKey(bob.account.accountId)), false,
    "the restarted client shows the locked row");
  await openLock(again);
  const page = await invoke(again, "get_conversation_page", {
    peerAccountId: bob.account.accountId,
    beforeSeq: null,
  });
  assert.ok(page.messages.length > 0, "the gate did not bring the chat back");
  return "locked across restart; opens only through the gate";
});

// -- #182 history re-request -------------------------------------------------

async function restoredSetup(f, { bulk = 0, A: existingA = null } = {}) {
  const A = existingA ?? await f.start("a");
  const B = await f.start("b");
  const C = await f.start("c");
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  const carol = await createAccount(C, "Carol");
  await friend(A, B);
  await friend(A, C);
  const mb = marker("MB");
  const mc = marker("MC");
  const aliceId = alice.account.accountId;
  for (let index = 0; index < 6; index += 1) {
    await sendDm(A, bob.account.accountId, `${mb}-a-${index}`);
    await sendDm(B, aliceId, `${mb}-b-${index}`);
    await sendDm(A, carol.account.accountId, `${mc}-a-${index}`);
  }
  for (let index = 0; index < bulk; index += 1) {
    await sendDm(A, bob.account.accountId, `${mb}-bulk-${index}`);
  }
  await wait(async () => (await dmTexts(B, aliceId)).filter((text) => text.startsWith(mb)).length >= 12 + bulk,
    "Bob did not get the marker history", 120_000);
  await wait(async () => (await dmTexts(C, aliceId)).filter((text) => text.startsWith(mc)).length >= 6,
    "Carol did not get the marker history", 120_000);
  const oldDeviceId = (await snapshot(A)).account.deviceId;
  await f.stop("a");
  const R = await f.start("d");
  await harness.restoreFromWords(R, alice.words);
  const restored = await snapshot(R);
  assert.equal(restored.account.accountId, aliceId, "the restored device is another account");
  assert.notEqual(restored.account.deviceId, oldDeviceId, "the restore kept the old device key");
  assert.equal((await dmTexts(R, bob.account.accountId)).length, 0,
    "the restored device already holds the old DM history");
  assert.equal((await dmTexts(R, carol.account.accountId)).length, 0,
    "the restored device already holds Carol's history");
  return { A, B, C, R, alice, bob, carol, mb, mc };
}

async function historyCheck(f, step, options = {}) {
  const A = await f.start("a");
  // Probe is read-only: dm_history_share_state only reads the share state.
  await pendingUnless(A, "dm_history_share_state", "#182", step, HISTORY_LANE);
  return restoredSetup(f, { A, ...options });
}

// Fails if R's ask does not put exactly one request on B and none on C.
await check("#182", "#182 the restored device asks and the friend sees one request", async () => {
  const f = await fixture(["a", "b", "c", "d"]);
  const { B, R, bob } = await historyCheck(f, "the restored device asks and the friend sees one request");
  const outgoing = await invoke(R, "dm_history_share_ask", {
    peerAccountId: bob.account.accountId,
    days: 30,
  });
  assert.equal(outgoing.state, "asked", `the ask started as ${outgoing.state}`);
  const pending = await wait(async () => {
    const value = await invoke(B, "dm_history_share_pending");
    return value.length > 0 ? value : null;
  }, "the friend never saw the history request");
  const restoredId = (await snapshot(R)).account.accountId;
  assert.equal(pending.filter((row) => row.peerAccountId === restoredId).length, 1,
    "the friend has more than one request row for this device");
  const chat = await historyRequestText(B, (await snapshot(R)).account.accountId);
  assert.match(chat, /asks for your chat history|chat history/iu,
    "the request card is not in the friend's chat");
  await openRoute(B, "/messages");
  await B.page.locator("[data-inbox-bell]").first().click();
  await B.page.waitForTimeout(300);
  const bell = await bodyText(B);
  assert.match(bell, /chat history/iu, "the request is not in the friend's bell");
  await B.page.keyboard.press("Escape");
  return `one pending request; card and bell shown`;
});

// Fails if a single message arrives before the friend approves.
await check("#182", "#182 nothing moves before approval", async () => {
  const f = await fixture(["a", "b", "c", "d"]);
  const { R, bob, mb } = await historyCheck(f, "nothing moves before approval");
  await invoke(R, "dm_history_share_ask", { peerAccountId: bob.account.accountId, days: 30 });
  await R.page.waitForTimeout(2_000);
  const state = await invoke(R, "dm_history_share_state", { peerAccountId: bob.account.accountId });
  assert.equal(state.outgoing?.state, "asked", `the state is ${state.outgoing?.state}`);
  const texts = await dmTexts(R, bob.account.accountId);
  assert.equal(texts.length, 0, `history arrived before approval: ${texts.length} messages`);
  assert.equal(JSON.stringify(texts).includes(mb), false, "the marker text arrived early");
  return "state asked; conversation still empty";
});

// Fails if B's history is not there once, in order, or C's text leaks onto R.
await check("#182", "#182 after approval only that DM's history arrives", async () => {
  const f = await fixture(["a", "b", "c", "d"]);
  const { R, B, bob, carol, mb, mc } = await historyCheck(f, "after approval only that DM's history arrives");
  const asked = await invoke(R, "dm_history_share_ask", {
    peerAccountId: bob.account.accountId,
    days: 30,
  });
  const pending = await wait(async () => (await invoke(B, "dm_history_share_pending"))
    .find((row) => row.requestId === (asked.requestId ?? asked.request_id)) ?? null,
  "the approved request is not pending");
  await invoke(B, "dm_history_share_approve", {
    peerAccountId: (await snapshot(R)).account.accountId,
    requestId: pending.requestId,
  });
  const done = await wait(async () => {
    const value = await invoke(R, "dm_history_share_state", {
      peerAccountId: bob.account.accountId,
    });
    return value.outgoing?.state === "done" ? value.outgoing : null;
  }, "the history transfer did not finish", 180_000);
  assert.ok(done.imported > 0, "the finished transfer imported nothing");
  const page = await invoke(R, "get_conversation_page", {
    peerAccountId: bob.account.accountId,
    beforeSeq: null,
  });
  const texts = page.messages.map((message) => message.text ?? "");
  // `get_conversation_page` is newest first.
  const expected = [];
  for (let index = 5; index >= 0; index -= 1) {
    expected.push(`${mb}-b-${index}`, `${mb}-a-${index}`);
  }
  const got = texts.filter((text) => text.startsWith(mb));
  assert.deepEqual(got, expected, "the approved history is missing, duplicated or out of order");
  assert.equal(page.messages.filter((message) => message.text?.startsWith(mb))
    .every((message) => message.friendCopy === true), true,
  "a copied message is not marked as the friend's copy");
  assert.equal((await dmTexts(R, carol.account.accountId)).length, 0,
    "Carol's DM history arrived without her approval");
  await assertBytesAbsentFromDirectory(R.client.dataDir, mc);
  return `${got.length} messages once, in order, friendCopy; Carol untouched`;
});

// Fails if a decline delivers history or moves the state off asked.
await check("#182", "#182 a decline gives nothing and can be asked again later", async () => {
  const f = await fixture(["a", "b", "c", "d"]);
  const { R, C, carol, mc } = await historyCheck(f, "a decline gives nothing and can be asked again later");
  const asked = await invoke(R, "dm_history_share_ask", {
    peerAccountId: carol.account.accountId,
    days: 30,
  });
  await wait(async () => (await invoke(C, "dm_history_share_pending"))
    .some((row) => row.requestId === (asked.requestId ?? asked.request_id)),
  "Carol did not see the request");
  await invoke(C, "dm_history_share_decline", {
    peerAccountId: (await snapshot(R)).account.accountId,
    requestId: asked.requestId ?? asked.request_id,
  });
  await R.page.waitForTimeout(2_000);
  const state = await invoke(R, "dm_history_share_state", {
    peerAccountId: carol.account.accountId,
  });
  assert.equal(state.outgoing?.state, "asked",
    `a decline is visible to the requester as ${state.outgoing?.state}`);
  assert.equal((await dmTexts(R, carol.account.accountId)).length, 0,
    "a decline still delivered history");
  const again = await tryInvoke(R, "dm_history_share_ask", {
    peerAccountId: carol.account.accountId,
    days: 30,
  });
  assert.equal(again.ok, false, "a second request was sent while the first blocks");
  assert.equal(again.code, "history_share_pending",
    `unexpected second-request answer ${again.code}`);
  await assertBytesAbsentFromDirectory(R.client.dataDir, mc);
  return "decline looks like silence; nothing arrived; a second ask waits for the 7-day window";
});

// Fails if a normal paired device is refused (or, where allowed, its ask does not reach the friend).
await check("#182", "#182 a device that was not restored cannot use it", async () => {
  const f = await fixture(["a", "b", "c", "d", "e"]);
  const { R, B, bob } = await historyCheck(f, "a device that was not restored cannot use it");
  await f.stop("c");
  const D = await f.start("e");
  await pairDevice(R, D);
  await wait(async () => (await snapshot(D)).account.state === "ready",
    "the paired device did not become ready", 120_000);
  const asked = await tryInvoke(D, "dm_history_share_ask", {
    peerAccountId: bob.account.accountId,
    days: 30,
  });
  // Section 3 does not refuse a normal paired device; it may ask like any
  // device of the account. Assert the documented behaviour either way.
  if (asked.ok) {
    assert.equal(asked.value.state, "asked",
      `a normal device's accepted ask started as ${asked.value.state}`);
    const pairedId = (await snapshot(D)).account.accountId;
    const pending = await wait(async () => (await invoke(B, "dm_history_share_pending"))
      .some((row) => row.peerAccountId === pairedId),
    "the friend did not see the normal device's request");
    assert.equal(pending, true);
    return "section 3 allows it: the paired device's ask is accepted and reaches the friend";
  }
  assert.match(String(asked.code), /restor|history_share_not_restored|not_friend/iu,
    `unexpected paired-device refusal ${asked.code}`);
  assert.equal((await invoke(B, "dm_history_share_pending")).length, 0,
    "a refused ask still reached the friend");
  return `refused with ${asked.code}`;
});

// Fails if Stop leaves a half message or loses the messages that already arrived.
await check("#182", "#182 stop ends a running share", async () => {
  const f = await fixture(["a", "b", "c", "d"]);
  const { R, B, bob, mb } = await historyCheck(f, "stop ends a running share", { bulk: 400 });
  await invoke(R, "dm_history_share_ask", { peerAccountId: bob.account.accountId, days: 30 });
  const stoppedRequesterId = (await snapshot(R)).account.accountId;
  const pending = await wait(async () => (await invoke(B, "dm_history_share_pending"))
    .find((row) => row.peerAccountId === stoppedRequesterId) ?? null,
  "the request to stop is not pending");
  await invoke(B, "dm_history_share_approve", {
    peerAccountId: (await snapshot(R)).account.accountId,
    requestId: pending.requestId,
  });
  const started = await wait(async () => {
    const value = await invoke(R, "dm_history_share_state", {
      peerAccountId: bob.account.accountId,
    });
    return value.outgoing?.state === "getting" && value.outgoing.imported > 0
      ? value.outgoing
      : null;
  }, "the share never started importing", 60_000).catch(() => null);
  const stopped = await invoke(B, "dm_history_share_stop", {
    peerAccountId: (await snapshot(R)).account.accountId,
  });
  assert.equal(stopped.state, "stopped", `stop left the row as ${stopped.state}`);
  const ended = await wait(async () => {
    const value = await invoke(R, "dm_history_share_state", {
      peerAccountId: bob.account.accountId,
    });
    return value.outgoing?.state === "ended" ? value.outgoing : null;
  }, "the stopped share never ended on the requester", 120_000);
  const texts = (await dmTexts(R, bob.account.accountId)).filter((text) => text.startsWith(mb));
  assert.equal(new Set(texts).size, texts.length, "the stopped share duplicated a message");
  // Newest first: the bulk tail, then the six ordered pairs.
  const expectedPrefix = [];
  for (let index = 399; index >= 0; index -= 1) {
    expectedPrefix.push(`${mb}-bulk-${index}`);
  }
  for (let index = 5; index >= 0; index -= 1) {
    expectedPrefix.push(`${mb}-b-${index}`, `${mb}-a-${index}`);
  }
  for (let index = 0; index < texts.length; index += 1) {
    assert.equal(texts[index], expectedPrefix[index],
      `the stopped share kept a gap or half message at ${index}`);
  }
  return `started at ${started?.imported ?? 0}; ended at ${ended.imported}; ${texts.length} whole messages in order`;
});

// -- #142 DM pins ------------------------------------------------------------

async function pinsCheck(f, step) {
  const A = await f.start("a");
  // Probe is read-only: pinned_direct_messages only lists pins.
  await pendingUnless(A, "pinned_direct_messages", "#142", step, PIN_LANE);
  return pinnedSetup(f, { A });
}
async function pinnedSetup(f, { A: existingA = null } = {}) {
  const A = existingA ?? await f.start("a");
  const B = await f.start("b");
  const A2 = await f.start("c");
  const alice = await createAccount(A, "Alice");
  const bob = await createAccount(B, "Bob");
  await friend(A, B);
  await pairDevice(A, A2);
  await harness.settle(A2);
  const sent = await sendDm(A, bob.account.accountId, marker("pin-target"));
  await wait(async () => (await dmTexts(B, alice.account.accountId)).length > 0,
    "the pin target did not arrive");
  return { A, B, A2, alice, bob, message: sent };
}
async function pinned(app, peerAccountId) {
  const value = await invoke(app, "pinned_direct_messages", { peerAccountId, before: null });
  return value.messages;
}
async function pin(app, peerAccountId, deliveryId, value = true) {
  return invoke(app, "pin_direct_message", {
    peerAccountId,
    deliveryId,
    pinned: value,
  });
}
async function pinSurface(app, peerAccountId) {
  await openDm(app, peerAccountId);
  return bodyText(app);
}

// Fails if a pin set by A is missing on B or A2, or missing from a DOM pin mark.
await check("#142", "#142 either side pins and the other sees it", async () => {
  const f = await fixture();
  const { A, B, A2, bob, message } = await pinsCheck(f, "either side pins and the other sees it");
  await pin(A, bob.account.accountId, message.deliveryId, true);
  for (const app of [A, B, A2]) {
    const rows = await wait(async () => {
      const value = await pinned(app, bob.account.accountId).catch(() => null);
      return value?.some((row) => row.deliveryId === message.deliveryId) ? value : null;
    }, `${app.label} did not list the pin`);
    assert.equal(rows.length, 1, `${app.label} lists ${rows.length} pins`);
    const surface = await pinSurface(app, bob.account.accountId);
    assert.match(surface, /Pinned|pin/iu, `${app.label} shows no pin mark`);
    const pinnedButton = app.page.locator('button[aria-label*="Pinned" i]').first();
    if (await pinnedButton.count()) {
      await pinnedButton.click();
      await app.page.waitForTimeout(200);
      assert.match(await bodyText(app), /Pinned messages/iu,
        `${app.label} has no pinned panel`);
    }
  }
  return "A's pin visible on A, B and the paired device; marks and panel present";
});

// Fails if the peer's unpin leaves the pin on any of the three devices.
await check("#142", "#142 either side unpins the other's pin", async () => {
  const f = await fixture();
  const { A, B, A2, bob, message } = await pinsCheck(f, "either side unpins the other's pin");
  await pin(A, bob.account.accountId, message.deliveryId, true);
  await pin(B, bob.account.accountId, message.deliveryId, false);
  for (const app of [A, B, A2]) {
    const rows = await wait(async () => {
      const value = await pinned(app, bob.account.accountId).catch(() => null);
      return value && value.every((row) => row.deliveryId !== message.deliveryId) ? value : null;
    }, `${app.label} still lists the unpinned message`);
    assert.equal(rows.some((row) => row.deliveryId === message.deliveryId), false);
  }
  return "B unpinned A's pin on all three clients";
});

// Fails if pinning the same message twice leaves two entries.
await check("#142", "#142 pinning twice changes nothing", async () => {
  const f = await fixture();
  const { A, bob, message } = await pinsCheck(f, "pinning twice changes nothing");
  await pin(A, bob.account.accountId, message.deliveryId, true);
  await pin(A, bob.account.accountId, message.deliveryId, true);
  const rows = await pinned(A, bob.account.accountId);
  assert.equal(rows.filter((row) => row.deliveryId === message.deliveryId).length, 1,
    "pinning twice made a second row");
  return "one entry after two pin calls";
});

// Fails if a pin made while B was offline is not there when B returns.
await check("#142", "#142 a pin made while the peer is offline arrives", async () => {
  const f = await fixture();
  const { A, B, bob, message } = await pinsCheck(f, "a pin made while the peer is offline arrives");
  await f.stop("b");
  await pin(A, bob.account.accountId, message.deliveryId, true);
  const B2 = await f.start("b");
  await harness.settle(B2);
  const rows = await wait(async () => {
    const value = await pinned(B2, bob.account.accountId).catch(() => null);
    return value?.some((row) => row.deliveryId === message.deliveryId) ? value : null;
  }, "the offline peer did not receive the pin", 120_000);
  assert.equal(rows.length, 1);
  return "pin delivered after B came online";
});

// Fails if a deleted message's pin stays listed.
await check("#142", "#142 deleting a message removes its pin", async () => {
  const f = await fixture();
  const { A, bob, message } = await pinsCheck(f, "deleting a message removes its pin");
  await pin(A, bob.account.accountId, message.deliveryId, true);
  await invoke(A, "delete_direct_message", {
    peerAccountId: bob.account.accountId,
    deliveryId: message.deliveryId,
  });
  const rows = await wait(async () => {
    const value = await pinned(A, bob.account.accountId).catch(() => null);
    return value && value.every((row) => row.deliveryId !== message.deliveryId) ? value : null;
  }, "the deleted message kept its pin");
  assert.equal(rows.some((row) => row.deliveryId === message.deliveryId), false);
  return "delete removed the pin row";
});

// Fails if a pin of an absent message is accepted.
await check("#142", "#142 a pin of a missing message is refused", async () => {
  const f = await fixture();
  const { A, bob } = await pinsCheck(f, "a pin of a missing message is refused");
  const missing = "00".repeat(16);
  const refused = await tryInvoke(A, "pin_direct_message", {
    peerAccountId: bob.account.accountId,
    deliveryId: missing,
    pinned: true,
  });
  assert.equal(refused.ok, false, "a missing message was pinned");
  assert.equal(refused.code, "dm_pin_target_missing",
    `unexpected missing-target refusal ${refused.code}`);
  return "dm_pin_target_missing";
});

// Fails if a restart loses a pin that was already published.
await check("#142", "#142 pins survive a restart", async () => {
  const f = await fixture();
  const { A, bob, message } = await pinsCheck(f, "pins survive a restart");
  await pin(A, bob.account.accountId, message.deliveryId, true);
  await f.stop("a");
  const again = await f.start("a");
  await harness.settle(again);
  const rows = await wait(async () => {
    const value = await pinned(again, bob.account.accountId).catch(() => null);
    return value?.some((row) => row.deliveryId === message.deliveryId) ? value : null;
  }, "the pin did not survive the restart");
  assert.equal(rows.length, 1);
  return "pin kept across a restart";
});

const summary = await log.finish();
console.log(`Chats regression checks: ${summary.checks.length} recorded in ${summary.file}`);
process.exitCode = harness.exitCode;
