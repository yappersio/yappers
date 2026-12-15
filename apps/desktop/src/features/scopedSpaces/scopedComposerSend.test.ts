// G0 re-review findings, each driven from the composer's draft to the Tauri send command and through
// a restart, over the real modules (`test/sendWorld.ts`). Only `invoke` is faked.

import { beforeEach, describe, expect, it, vi } from "vitest";

import { createConversationDrafts } from "../composer/conversationDrafts";
import { hydrateDurableSends } from "../composer/durableSends";
import { listPendingSends } from "../../bridge/pendingSendsBridge";
import { SEND_DISCARD_FAILED } from "../../state/sendQueue";
import type { SpaceReference } from "../../state/sendIntents";
import {
  ACCOUNT, CHANNEL, NEWS, PEER, SPACE, STAFF, channelComposer, conversationComposer, holdWrites, installNative, keptIntents, knowChannels,
  native, restart, session, settle,
} from "../../test/sendWorld";


vi.mock("@tauri-apps/api/core", async (load) => ({
  ...await load<typeof import("@tauri-apps/api/core")>(),
  invoke: vi.fn(),
}));
vi.mock("./scopedChannelMessagesQuery", () => ({ loadScopedChannelMessages: vi.fn() }));
vi.mock("../messages/ConversationQueryAdapter", () => ({
  conversationQueryAdapter: { loadNewest: vi.fn(), refreshAfterSend: vi.fn() },
}));

beforeEach(installNative);

const span = (start: number, name: string, id: string): SpaceReference =>
  ({ start, end: start + 1 + name.length, kind: "channel", id });

const sent = () => native.sends.map(({ text, references }) => ({ text, references }));

describe("desktop send regressions", () => {
  it("releases an offline issue number in order only after confirmation and a fresh channel check", async () => {
    const view = channelComposer(session({ heldAtStart: true }), CHANNEL);
    const text = "fixed in PR #42, see #staff";
    view.type(text);
    await view.enter();
    view.type("later");
    await view.enter();
    const ids = native.rows.map(row => row.requestId);
    native.channels = [];
    await restart();
    expect(native.rows[0]?.errorCode).toBe("scoped_channel_unverified");
    const world = await restart();
    const first = world.scoped.store.getState().rows[`${SPACE}:${CHANNEL}`]![0]!;
    world.scoped.retry(first.localId);
    await settle();
    expect(sent()).toEqual([]);
    native.channels = [{ channelId: STAFF, name: "staff", isPrivate: true }];
    world.scoped.retry(first.localId, "scoped_channel_unverified");
    await settle();
    await restart();
    expect(sent()).toEqual([{ text, references: [span(text.indexOf("#staff"), "staff", STAFF)] },
      { text: "later", references: [] }]);
    expect(native.sends.map(row => row.requestId)).toEqual(ids);
  });

  it.each([1, 2])("lets the reader confirm a v%i hashtag but still requires a readable list", async v => {
    const text = "see #release";
    const intent = JSON.stringify({ v, kind: "space", spaceId: SPACE, channelId: CHANNEL, text });
    native.rows.push({ requestId: "a".repeat(32), intent, createdAtMs: 1, state: "queued", errorCode: null });
    native.channels = [];
    const world = await restart();
    const id = world.scoped.store.getState().rows[`${SPACE}:${CHANNEL}`]![0]!.localId;
    native.channels = null;
    world.scoped.retry(id, "scoped_channel_unverified");
    await vi.waitFor(() => expect(native.rows[0]?.errorCode).toBe("scoped_busy"));
    expect(sent()).toEqual([]);
    native.channels = [];
    world.scoped.retry(id);
    await settle();
    expect(native.rows[0]?.errorCode).toBe("scoped_channel_unverified");
    world.scoped.retry(id, "scoped_channel_unverified");
    await settle();
    expect(sent()).toEqual([{ text, references: [] }]);
  });

  it.each([["staff", "Staff"], ["staff", "STAFF"], ["café", "CAFE\u0301"], ["cafe\u0301", "café"]])(
    "preserves the typed UTF-16 span for private %s written as %s", async (name, typed) => {
      native.channels = [{ channelId: STAFF, name, isPrivate: true }];
      const view = channelComposer(session({ heldAtStart: true }), CHANNEL);
      const text = `🔎 #${typed} now`;
      const references = [span(3, typed, STAFF)];
      view.type(text);
      await view.enter();
      expect(keptIntents()[0]?.intent).toMatchObject({ text, references });
      knowChannels([{ channelId: STAFF, name: "renamed", isPrivate: true }]);
      await restart();
      expect(sent()).toEqual([{ text, references }]);
    },
  );

  it("refuses a decomposed private name too large for a native span", async () => {
    native.channels = [{ channelId: STAFF, name: "é".repeat(50), isPrivate: true }];
    const view = channelComposer(session(), CHANNEL);
    view.type(`#${"e\u0301".repeat(50)}`);
    await expect(view.enter()).rejects.toMatchObject({ code: "invalid_send_request" });
    expect(native.rows).toEqual([]);
    expect(native.sends).toEqual([]);
  });

  it.each([false, true])("holds an unchecked name after an offline rename, restart=%s", async reload => {
    let world = session({ heldAtStart: true });
    const view = channelComposer(world, CHANNEL);
    view.type("see #staff");
    await view.enter();
    view.type("later");
    await view.enter();
    native.channels = [{ channelId: STAFF, name: "team", isPrivate: true }];
    if (reload) world = await restart();
    else world.scoped.release();
    await settle();
    expect(sent()).toEqual([]);
    const first = world.scoped.store.getState().rows[`${SPACE}:${CHANNEL}`]![0]!;
    expect(world.scoped.store.getState().status[first.localId]?.state).toBe("failed");
    native.channels = [{ channelId: STAFF, name: "staff", isPrivate: true }];
    world.scoped.retry(first.localId);
    await settle();
    expect(sent()).toEqual([{ text: "see #staff", references: [span(4, "staff", STAFF)] },
      { text: "later", references: [] }]);
  });

  it("refreshes a cached public name before keeping a newly private channel", async () => {
    knowChannels([{ channelId: STAFF, name: "staff", isPrivate: false }]);
    native.channels = [{ channelId: STAFF, name: "staff", isPrivate: true }];
    const view = channelComposer(session({ heldAtStart: true }), CHANNEL);
    view.type("#staff");
    await view.enter();
    expect(keptIntents()[0]?.intent).toMatchObject({ references: [span(0, "staff", STAFF)] });
  });

  it.each([1, 2])("holds an older v%i row without evidence of a channel check", async v => {
    const intent = JSON.stringify({ v, kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "see #staff" });
    native.rows.push({ requestId: "a".repeat(32), intent, createdAtMs: 1, state: "queued", errorCode: null });
    native.channels = [{ channelId: STAFF, name: "renamed", isPrivate: true }];
    await restart();
    expect(sent()).toEqual([]);
    expect(native.rows[0]?.errorCode).toBe("scoped_channel_unverified");
  });

  it("allows a public name verified after an outage", async () => {
    const view = channelComposer(session({ heldAtStart: true }), CHANNEL);
    view.type("see #News");
    await view.enter();
    native.channels = [{ channelId: NEWS, name: "news", isPrivate: false }];
    await restart();
    expect(sent()).toEqual([{ text: "see #News", references: [] }]);
  });

  it("retains cached private spans but distrusts missing names when refreshing fails", async () => {
    knowChannels([{ channelId: STAFF, name: "staff", isPrivate: true }]);
    const view = channelComposer(session({ heldAtStart: true }), CHANNEL);
    view.type("#staff and #missing");
    await view.enter();
    expect(keptIntents()[0]?.intent).toMatchObject({ references: [span(0, "staff", STAFF)] });
    native.channels = [{ channelId: STAFF, name: "renamed", isPrivate: true }];
    await restart();
    expect(sent()).toEqual([]);
    expect(native.rows[0]?.state).toBe("failed");
  });

  it("resumes a refused save only once the same intent is explicitly retried", async () => {
    const view = conversationComposer(session({ heldAtStart: true }), PEER);
    view.type("again");
    native.commitThenFail = true;
    await expect(view.enter()).rejects.toBeDefined();
    const requestId = native.rows[0]!.requestId;
    expect(native.rows[0]?.state).toBe("failed");
    await view.enter();
    expect(native.rows).toMatchObject([{ requestId, state: "queued" }]);
    await restart();
    expect(native.sends).toMatchObject([{ requestId, text: "again" }]);
  });

  it("keeps a longer public pick alongside an unpicked name and a private match", async () => {
    native.channels = [{ channelId: STAFF, name: "staff", isPrivate: true },
      { channelId: NEWS, name: "staff room", isPrivate: false }];
    const view = channelComposer(session({ heldAtStart: true }), CHANNEL);
    view.pick("staff room", NEWS);
    view.type(`${view.text}and #general #staff`);
    const text = view.text;
    await view.enter();
    await restart();
    expect(sent()).toEqual([{ text, references: [span(0, "staff room", NEWS), span(text.lastIndexOf("#"), "staff", STAFF)] }]);
  });

  it.each(["dm", "space"])("cancels a refused but committed %s as soon as its text is erased", async kind => {
    const world = session();
    const view = kind === "dm" ? conversationComposer(world, PEER) : channelComposer(world, CHANNEL);
    view.type("never mind");
    native.commitThenFail = true;
    await expect(view.enter()).rejects.toBeDefined();
    expect(native.rows).toHaveLength(1);
    view.type("");
    // Restart can read the row before the asynchronous deletion finishes.
    await restart();
    expect(native.sends).toEqual([]);
    expect(native.rows).toEqual([]);
    expect(world.sends.unsettled(view.key)).toEqual([]);
  });

  it("keeps a replacement draft and blocks the erased request even if deletion fails", async () => {
    const world = session();
    const view = channelComposer(world, CHANNEL);
    view.type("original");
    native.commitThenFail = true;
    await expect(view.enter()).rejects.toBeDefined();
    native.discardFails = true;
    world.drafts.setFree(view.key, "new draft");
    await settle();
    expect(native.rows[0]?.errorCode).toBe(SEND_DISCARD_FAILED);
    await hydrateDurableSends(ACCOUNT, { list: listPendingSends }, world, () => true);
    native.discardFails = false;
    await view.enter();
    await settle();
    await restart();
    expect(native.sends.map(send => send.text)).toEqual(["new draft"]);
    expect(native.rows).toEqual([]);
  });

  it.each([".staff", "🔒staff", "staff"])("keeps #%s through a rename before dispatch", async name => {
    native.channels = [{ channelId: STAFF, name, isPrivate: true }];
    const text = `see #${name}`;
    const references = [span(4, name, STAFF)];
    const world = session({ heldAtStart: true });
    const view = channelComposer(world, CHANNEL);
    view.type(text);
    await view.enter();
    expect(keptIntents()[0]?.intent).toMatchObject({ references });
    expect(native.channelReads).toBe(1);
    knowChannels([{ channelId: STAFF, name: "team", isPrivate: true }]);
    world.scoped.release();
    await settle();
    expect(sent()).toEqual([{ text, references }]);
  });

  it.each([false, true])("uses the saved private span with a warm cache, restart=%s", async reload => {
    knowChannels([{ channelId: STAFF, name: ".staff", isPrivate: true }]);
    const world = session({ heldAtStart: true });
    const view = channelComposer(world, CHANNEL);
    view.type("see #.staff");
    await view.enter();
    knowChannels([{ channelId: STAFF, name: "team", isPrivate: true }]);
    if (reload) await restart();
    else world.scoped.release();
    await settle();
    expect(sent()).toEqual([{ text: "see #.staff", references: [span(4, ".staff", STAFF)] }]);
  });

  it("repairs a version 1 picker offset before treating it as coverage", async () => {
    const text = "#news hi #staff";
    const intent = JSON.stringify({ v: 1, kind: "space", spaceId: SPACE, channelId: CHANNEL, text,
      references: [span(0, "news", NEWS), span(7, "staff", STAFF)] });
    native.rows.push({ requestId: "a".repeat(32), intent, createdAtMs: 1, state: "queued", errorCode: null });
    knowChannels([{ channelId: STAFF, name: "staff", isPrivate: true }]);
    await restart();
    expect(sent()).toEqual([{ text, references: [span(0, "news", NEWS), span(9, "staff", STAFF)] }]);
  });

  it.each(["dm", "space"])("a stale startup snapshot cannot restore a replaced %s", async kind => {
    const world = session({ heldAtStart: true });
    const view = kind === "dm" ? conversationComposer(world, PEER) : channelComposer(world, CHANNEL);
    let finish!: (rows: typeof native.rows) => void;
    const loading = hydrateDurableSends(ACCOUNT, { list: () => new Promise(resolve => { finish = resolve; }) },
      world, () => true);
    view.type("original");
    native.commitThenFail = true;
    await expect(view.enter()).rejects.toBeDefined();
    const stale = await listPendingSends();
    view.type("replacement");
    await view.enter();
    finish(stale);
    await loading;
    await settle();
    expect(native.sends.map(send => send.text)).toEqual(["replacement"]);
  });

  it("a cancelled reply stays cancelled across a restart even when deletion fails", async () => {
    const view = channelComposer(session(), CHANNEL);
    view.reply({ targetId: "9".repeat(64), authorAccountId: PEER, authorName: "Ada", own: false, excerpt: "q", hasAttachments: false });
    view.type("answer");
    native.commitThenFail = true;
    await expect(view.enter()).rejects.toBeDefined();
    view.reply(null);
    native.discardFails = true;
    await expect(view.enter()).rejects.toBeDefined();
    const world = await restart();
    expect(native.sends).toEqual([]);
    expect(native.rows[0]?.errorCode).toBe(SEND_DISCARD_FAILED);
    expect(Object.values(world.scoped.store.getState().status)[0]?.discard).toBe("failed");
  });

  it("leaves a lost acknowledgement with the draft on owner remount", async () => {
    const world = session();
    const view = conversationComposer(world, PEER);
    view.type("original");
    native.commitThenFail = true;
    await expect(view.enter()).rejects.toBeDefined();
    await hydrateDurableSends(ACCOUNT, { list: listPendingSends }, world, () => true);
    await settle();
    expect(native.sends).toEqual([]);
    view.type("replacement");
    await view.enter();
    await restart();
    expect(native.sends.map(send => send.text)).toEqual(["replacement"]);
  });

  it("keeps saving after a failed load and resumes in the original order", async () => {
    const old = channelComposer(session({ heldAtStart: true }), CHANNEL);
    old.type("first");
    await old.enter();
    const world = session({ heldAtStart: true });
    await expect(hydrateDurableSends(ACCOUNT, { list: async () => { throw Error("storage"); } },
      world, () => true)).rejects.toThrow("storage");
    const view = channelComposer(world, CHANNEL);
    view.type("second");
    await view.enter();
    await settle();
    expect(keptIntents().map(row => row.intent?.text)).toEqual(["first", "second"]);
    expect(native.sends).toEqual([]);
    await hydrateDurableSends(ACCOUNT, { list: listPendingSends }, world, () => true);
    await settle();
    expect(native.sends.map(send => send.text)).toEqual(["first", "second"]);
  });

  it("only notifies the member picked in this submission", async () => {
    const world = session({ heldAtStart: true });
    const view = channelComposer(world, CHANNEL);
    for (const [name, id] of [["Ann", PEER], ["Anna", ACCOUNT]] as const) {
      const pick = { reference: { start: 0, end: name.length + 1, kind: "member" as const, id } };
      world.drafts.replace(view.key, 0, 0, `@${name} `, pick);
      await view.enter();
    }
    expect(keptIntents()[1]?.intent).toMatchObject({ mentions: [ACCOUNT] });
    await restart();
    expect(native.sends.map(send => send.mentions)).toEqual([[PEER], [ACCOUNT]]);
  });

  it("a lost save response keeps a typed private reference even after a rename", async () => {
    knowChannels([{ channelId: STAFF, name: "staff", isPrivate: true }]);
    const view = channelComposer(session(), CHANNEL);
    view.type("  see #staff");
    native.commitThenFail = true;
    await expect(view.enter()).rejects.toBeDefined();
    const id = native.rows[0]!.requestId;
    knowChannels([{ channelId: STAFF, name: "team", isPrivate: true }]);
    await view.enter();
    await settle();
    expect(native.sends).toMatchObject([{ requestId: id, references: [span(4, "staff", STAFF)] }]);
  });

  it("refuses to guess when the bad version 1 offset cannot be repaired", async () => {
    const intent = JSON.stringify({ v: 1, kind: "space", spaceId: SPACE, channelId: CHANNEL,
      text: "old #staff", references: [span(2, "staff", STAFF)] });
    native.rows.push({ requestId: "a".repeat(32), intent, createdAtMs: 1, state: "queued", errorCode: null });
    knowChannels([]);
    const world = await restart();
    expect(native.sends).toEqual([]);
    expect(Object.values(world.scoped.store.getState().status)[0]?.state).toBe("failed");
  });
});

function deferredCheck() {
  let pass!: (passed: boolean) => void;
  const promise = new Promise<boolean>((resolve) => { pass = resolve; });
  return { check: () => promise, pass };
}

describe("finding 1: a pick before another moves every later span by exactly its own edit", () => {
  it.each([
    // "#ne " typed at the start and completed: the pick lengthens the text before the private span.
    ["lengthens", "#ne hi ", 3],
    // A long word picked down to "#news": the pick shortens it.
    ["shortens", "#newsletterarchive hi ", 3],
  ])("keeps the private span exact when a pick before it %s the text, in the kept intent, at the send command and after a restart", async (_label, lead, caret) => {
    const world = session({ heldAtStart: true });
    const view = channelComposer(world, CHANNEL);
    view.type("hi ");
    view.pick("staff", STAFF);
    expect(view.references).toEqual([span(3, "staff", STAFF)]);
    view.type(`${lead}${view.text.slice(3)}`);
    expect(view.pickAt(caret, "news", NEWS)).toBe(true);
    expect(view.text).toBe("#news hi #staff ");
    expect(view.references).toEqual([span(0, "news", NEWS), span(9, "staff", STAFF)]);
    expect(await view.enter()).toBe("sent");
    expect(keptIntents()[0]?.intent).toMatchObject({ references: [span(0, "news", NEWS), span(9, "staff", STAFF)] });
    await restart();
    expect(sent()).toEqual([{ text: "#news hi #staff", references: [span(0, "news", NEWS), span(9, "staff", STAFF)] }]);
  });

  it("refuses a pick or an edit that would reach text still being kept", async () => {
    const world = session();
    const view = channelComposer(world, CHANNEL);
    view.type("first");
    const gate = holdWrites();
    const sending = view.enter();
    expect(view.text).toBe("first\n");
    expect(view.type("firs\n")).toBe(false);
    expect(view.pick("news", NEWS, 0)).toBe(false);
    expect(view.type("first\nnext")).toBe(true);
    gate.resolve();
    await sending;
    expect(view.text).toBe("next");
  });
});

describe("finding 2: the draft's span survives an edit across a remount, and a typed name is covered without a channel cache", () => {
  it("leaves the channel's draft and its span alone while an edit opens, remounts and is cancelled", async () => {
    const world = session();
    const view = channelComposer(world, CHANNEL);
    view.pick("staff", STAFF);
    // An edit has its own draft; a remount gives it a new one; cancelling drops it.
    const firstEdit = createConversationDrafts();
    firstEdit.type("edit", "an older message");
    const remountedEdit = createConversationDrafts();
    remountedEdit.type("edit", "an older message");
    remountedEdit.forget("edit");
    expect(world.drafts.read(view.key)).toMatchObject({ text: "#staff ", references: [span(0, "staff", STAFF)] });
    await view.enter();
    await settle();
    expect(sent()).toEqual([{ text: "#staff", references: [span(0, "staff", STAFF)] }]);
  });

  it("covers a typed private name at the send boundary after a restart with no channel list read yet", async () => {
    native.channels = [{ channelId: STAFF, name: "staff", isPrivate: true }];
    const world = session({ heldAtStart: true });
    const view = channelComposer(world, CHANNEL);
    view.type("see #staff");
    expect(await view.enter()).toBe("sent");
    expect(keptIntents()[0]?.intent).toMatchObject({ references: [span(4, "staff", STAFF)] });
    await restart();
    expect(native.channelReads).toBe(1);
    expect(sent()).toEqual([{ text: "see #staff", references: [span(4, "staff", STAFF)] }]);
  });

  it("keeps the span of a typed private name with the intent when the channel list is known", async () => {
    knowChannels([{ channelId: STAFF, name: "staff", isPrivate: true }]);
    const world = session({ heldAtStart: true });
    const view = channelComposer(world, CHANNEL);
    view.type("see #staff");
    await view.enter();
    expect(keptIntents()[0]?.intent).toMatchObject({ references: [span(4, "staff", STAFF)] });
  });

  it("never sends a name it could not check: no channel list, no send", async () => {
    const world = session();
    const view = channelComposer(world, CHANNEL);
    view.type("see #staff");
    await view.enter();
    await vi.waitFor(() => expect(world.scoped.store.getState().status[world.scoped.store.getState().rows[`${"d".repeat(64)}:${CHANNEL}`]![0]!.localId]?.state).toBe("failed"));
    expect(native.sends).toEqual([]);
  });
});

describe("finding 3: a retry never duplicates or changes a message the device may already keep", () => {
  it("sends once when the retry's check blocks once before passing", async () => {
    const world = session();
    const view = channelComposer(world, CHANNEL);
    view.type("hello");
    native.commitThenFail = true;
    await expect(view.enter()).rejects.toEqual({ code: "pending_send_storage_failed" });
    view.checkWith(async () => false);
    expect(await view.enter()).toBe("blocked");
    view.checkWith(undefined);
    expect(await view.enter()).toBe("sent");
    await settle();
    await restart();
    expect(sent()).toEqual([{ text: "hello", references: [] }]);
  });

  it("holds a changed message while the old request cannot be discarded, and sends only the new one", async () => {
    const world = session();
    const view = channelComposer(world, CHANNEL);
    view.type("hello");
    native.commitThenFail = true;
    await expect(view.enter()).rejects.toBeDefined();
    view.type("hello, fixed");
    native.discardFails = true;
    await expect(view.enter()).rejects.toEqual({ code: SEND_DISCARD_FAILED });
    expect(view.text).toBe("hello, fixed");
    await settle();
    expect(native.sends).toEqual([]);
    native.discardFails = false;
    expect(await view.enter()).toBe("sent");
    await settle();
    await restart();
    expect(sent().map(({ text }) => text)).toEqual(["hello, fixed"]);
  });

  it("does not keep the cancelled reply of an earlier attempt", async () => {
    const world = session();
    const view = channelComposer(world, CHANNEL);
    view.type("hello");
    view.reply({ targetId: "9".repeat(64), authorAccountId: PEER, authorName: "Ada", own: false, excerpt: "q", hasAttachments: false });
    native.commitThenFail = true;
    await expect(view.enter()).rejects.toBeDefined();
    view.reply(null);
    await view.enter();
    await settle();
    await restart();
    expect(native.sends.map(({ text, replyTo }) => [text, replyTo])).toEqual([["hello", null]]);
  });
});

describe("finding 4: a later message never overtakes an earlier one", () => {
  it.each(["the first check answers last", "the first check answers first"])(
    "keeps and sends in Enter order when %s, also across a restart",
    async (order) => {
      const world = session({ heldAtStart: true });
      const first = channelComposer(world, CHANNEL);
      const go = deferredCheck();
      first.checkWith(go.check);
      first.type("go");
      const sendingGo = first.enter();
      // The channel opened again: the same draft, "go" still waiting in it.
      const reopened = channelComposer(world, CHANNEL);
      expect(reopened.text).toBe("go\n");
      const goodbye = deferredCheck();
      reopened.checkWith(goodbye.check);
      reopened.type("go\ngoodbye");
      const sendingGoodbye = reopened.enter();
      if (order === "the first check answers first") go.pass(true);
      goodbye.pass(true);
      await settle();
      go.pass(true);
      await Promise.all([sendingGo, sendingGoodbye]);
      expect(native.rows.map((row) => keptIntents().find((kept) => kept.requestId === row.requestId)?.intent?.text))
        .toEqual(["go", "goodbye"]);
      await restart();
      expect(native.sends.map(({ text }) => text)).toEqual(["go", "goodbye"]);
    },
  );

  it("gives a later message back with an earlier one the check blocked, so neither overtakes", async () => {
    const world = session();
    const view = channelComposer(world, CHANNEL);
    const go = deferredCheck();
    view.checkWith(go.check);
    view.type("go");
    const sendingGo = view.enter();
    view.checkWith(undefined);
    view.type("go\ngoodbye");
    const sendingGoodbye = view.enter();
    go.pass(false);
    expect(await sendingGo).toBe("blocked");
    expect(await sendingGoodbye).toBe("cancelled");
    expect(view.text).toBe("go\ngoodbye");
    await settle();
    expect(native.sends).toEqual([]);
    expect(native.rows).toEqual([]);
  });
});

describe("finding 5: Enter lets go of the draft only once the device keeps the message", () => {
  it("keeps the text in the draft while the check is out and while the write is not committed", async () => {
    // Held, as at a launch: the kept row stays in view.
    const world = session({ heldAtStart: true });
    const view = channelComposer(world, CHANNEL);
    const check = deferredCheck();
    view.checkWith(check.check);
    view.type("go");
    const gate = holdWrites();
    const sending = view.enter();
    // Interrupted before the check answers: the draft still holds it, the device nothing.
    expect(view.text).toBe("go\n");
    expect(native.rows).toEqual([]);
    check.pass(true);
    await settle();
    // Interrupted before the write commits: still in the draft.
    expect(view.text).toBe("go\n");
    expect(native.rows).toEqual([]);
    gate.resolve();
    await sending;
    expect(view.text).toBe("");
    expect(keptIntents().map(({ intent }) => intent?.text)).toEqual(["go"]);
  });

  it("keeps a direct message in its draft until the device keeps it", async () => {
    const world = session();
    const view = conversationComposer(world, PEER);
    view.type("hi there");
    const gate = holdWrites();
    const sending = view.enter();
    await settle();
    expect(view.text).toBe("hi there\n");
    gate.resolve();
    await sending;
    expect(view.text).toBe("");
  });
});
