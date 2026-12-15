// G0 re-review findings, each driven from the composer's draft to the Tauri send command and through
// a restart, over the real modules (`test/sendWorld.ts`). Only `invoke` is faked.

import { beforeEach, describe, expect, it, vi } from "vitest";

import { createConversationDrafts } from "../composer/conversationDrafts";
import type { SpaceReference } from "../../state/sendIntents";
import {
  CHANNEL, NEWS, PEER, STAFF, channelComposer, conversationComposer, holdWrites, installNative, keptIntents, knowChannels,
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
    const firstEdit = createConversationDrafts(1);
    firstEdit.type("edit", "an older message");
    const remountedEdit = createConversationDrafts(1);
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
    // Nothing known when it was kept; the restart's send reads the channel list first.
    expect(keptIntents()[0]?.intent).not.toHaveProperty("references");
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
    await expect(view.enter()).rejects.toEqual({ code: "pending_send_storage_failed" });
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
