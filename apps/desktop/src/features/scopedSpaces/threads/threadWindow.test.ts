// A thread's window over a scripted backend that pages as the real one does: newest first, strictly
// below a cursor, which names a position and not a row.

import { describe, expect, it } from "vitest";

import type { ScopedMessage } from "../../../bridge/scopedMessageDto";
import { SCOPED_WINDOW_MAX_ROWS } from "../scopedMessageWindow";
import { createThreadWindow, THREAD_PAGE_LIMIT } from "./threadWindow";

const id = (at: number) => at.toString(16).padStart(64, "0");

function reply(at: number, text = `reply ${at}`): ScopedMessage {
  return {
    messageId: id(at), createOperationId: id(at), authorAccountId: "a".repeat(64), authorDeviceId: "b".repeat(64),
    createdAtMs: at, edited: false, content: { kind: "available", text, attachments: [] }, delivery: null,
    reactions: [], pinned: false, blockedAuthor: false, replyTo: null,
  };
}

/** A thread of replies 1 to `count`. */
function thread(count: number) {
  const rows = new Map<number, ScopedMessage>();
  const add = (from: number, to = from) => { for (let at = from; at <= to; at += 1) rows.set(at, reply(at)); };
  add(1, count);
  const reads: (string | null)[] = [];
  let hold: Promise<void> | null = null;
  const window = createThreadWindow(async (before, limit) => {
    reads.push(before);
    const below = [...rows.keys()].filter((at) => before === null || at < Number(before)).sort((a, b) => b - a);
    const page = below.slice(0, limit);
    const answer = { messages: page.map((at) => rows.get(at)!), locked: false,
      nextCursor: below.length > page.length ? String(page.at(-1)) : null };
    if (hold !== null) await hold;
    return answer;
  });
  return {
    window, rows, add, reads,
    hold(until: Promise<void> | null) { hold = until; },
    held: () => window.getState().window.messages.map((row) => row.createdAtMs),
    textOf: (at: number) => {
      const content = window.getState().window.messages.find((row) => row.createdAtMs === at)?.content;
      return content?.kind === "available" ? content.text : null;
    },
  };
}

/** `from` down to `to`. */
const down = (from: number, to: number) => Array.from({ length: from - to + 1 }, (_, index) => from - index);

async function idle() {
  for (let turn = 0; turn < 200; turn += 1) await Promise.resolve();
}

describe("a thread whose older pages are loaded", () => {
  it("has no gap and no duplicate after one reply, nor after more than a page at once", async () => {
    const t = thread(150);
    await t.window.refresh();
    await t.window.loadOlder();
    expect(t.held()).toEqual(down(150, 51));
    t.add(151);
    await t.window.refresh();
    expect(t.held()).toEqual(down(151, 51));
    t.add(152, 290);
    await t.window.refresh();
    expect(t.held()).toEqual(down(290, 51));
    await t.window.loadOlder();
    expect(t.held()).toEqual(down(290, 1));
    expect(t.window.getState().window.nextCursor).toBeNull();
  });

  it("takes no more than the newest page for a reply while the reader follows the newest", async () => {
    const t = thread(150);
    await t.window.refresh();
    await t.window.loadOlder();
    t.add(151);
    t.reads.length = 0;
    await expect(t.window.refresh()).resolves.toBe(1);
    expect(t.reads).toEqual([null]);
  });

  it("shows an edit, a delete and a reaction in the rows the reader looks at", async () => {
    const t = thread(200);
    await t.window.refresh();
    await t.window.loadOlder();
    await t.window.loadOlder();
    t.window.noteReader(id(80));
    t.rows.set(85, reply(85, "edited"));
    t.rows.set(80, { ...reply(80), content: { kind: "deleted" } });
    t.rows.set(78, { ...reply(78), reactions: [{ emoji: "x", count: 1, reactedByMe: false }] });
    t.rows.delete(90);
    await t.window.refresh();
    expect(t.textOf(85)).toBe("edited");
    const rows = new Map(t.window.getState().window.messages.map((row) => [row.createdAtMs, row]));
    expect(rows.get(80)?.content.kind).toBe("deleted");
    expect(rows.get(78)?.reactions).toHaveLength(1);
    // The page that lost a row reaches one further down.
    expect(t.held()).toEqual(down(200, 50).filter((at) => at !== 90));
  });

  it("reads changed rows further down when the reader comes to them, each page once", async () => {
    const t = thread(300);
    await t.window.refresh();
    for (let page = 0; page < 5; page += 1) await t.window.loadOlder();
    expect(t.held()).toEqual(down(300, 1));
    t.rows.set(60, reply(60, "edited"));
    await t.window.refresh();
    expect(t.textOf(60)).toBe("reply 60");
    t.reads.length = 0;
    for (let at = 290; at >= 40; at -= 10) {
      t.window.noteReader(id(at));
      await idle();
    }
    expect(t.textOf(60)).toBe("edited");
    expect(t.reads).toHaveLength(5);
    expect(new Set(t.reads).size).toBe(5);
    expect(t.held()).toEqual(down(300, 1));
  });

  it("keeps an older page the reader asked for while a refresh was running", async () => {
    const t = thread(150);
    await t.window.refresh();
    t.add(151);
    let release!: () => void;
    t.hold(new Promise((resolve) => { release = resolve; }));
    const refreshing = t.window.refresh();
    const older = t.window.loadOlder();
    expect(await t.window.loadOlder()).toBe(false);
    release();
    t.hold(null);
    await Promise.all([refreshing, older]);
    expect(t.held()).toEqual(down(151, 51));
  });

  it("starts over at the newest page when more arrived than it may hold", async () => {
    const t = thread(60);
    await t.window.refresh();
    t.add(61, 2_000);
    await t.window.refresh();
    expect(t.held()).toEqual(down(2_000, 2_001 - SCOPED_WINDOW_MAX_ROWS));
    await t.window.loadOlder();
    expect(t.held().at(-1)).toBe(2_001 - SCOPED_WINDOW_MAX_ROWS - THREAD_PAGE_LIMIT);
  });
});

describe("the window's bound", () => {
  /** Pages up to the thread's start, the reader at the oldest loaded row, as a scroll up does. */
  async function pageUp(t: ReturnType<typeof thread>) {
    while (t.window.getState().window.nextCursor !== null) {
      t.window.noteReader(id(t.held().at(-1)!));
      await t.window.loadOlder();
      expect(t.held().length).toBeLessThanOrEqual(SCOPED_WINDOW_MAX_ROWS);
      expect(t.held()).toEqual(down(t.held()[0], t.held().at(-1)!));
    }
  }

  it("holds however far the reader pages up, and every row comes back on the way down", async () => {
    const t = thread(1_500);
    await t.window.refresh();
    // Replies that came meanwhile leave page ends close together; the way down is not slower for it.
    for (let at = 1_501; at <= 1_520; at += 1) { t.add(at); await t.window.refresh(); }
    await pageUp(t);
    expect(t.held().at(-1)).toBe(1);
    expect(t.window.getState().window.hasNewer).toBe(true);

    let pages = 0;
    while (t.window.getState().window.hasNewer) {
      const top = t.held()[0];
      t.window.noteReader(id(top));
      await t.window.loadNewer();
      pages += 1;
      expect(t.held()[0]).toBeGreaterThan(top);
      expect(t.held().length).toBeLessThanOrEqual(SCOPED_WINDOW_MAX_ROWS);
      expect(t.held()).toEqual(down(t.held()[0], t.held().at(-1)!));
    }
    expect(t.held()[0]).toBe(1_520);
    expect(pages).toBeLessThan(30);
  });

  it("keeps the reader's place when replies arrive far above, and goes back to the newest on request", async () => {
    const t = thread(1_000);
    await t.window.refresh();
    await pageUp(t);
    const before = t.held();
    t.add(1_001, 1_003);
    t.rows.set(10, reply(10, "edited"));
    await t.window.refresh();
    expect(t.held()).toEqual(before);
    expect(t.textOf(10)).toBe("edited");
    expect(await t.window.showNewest()).toBe(true);
    expect(t.held()).toEqual(down(1_003, 954));
    expect(t.window.getState().window.hasNewer).toBe(false);
  });

  it("never cuts the message being edited", async () => {
    const t = thread(1_000);
    await t.window.refresh();
    t.window.keepRows([id(990)]);
    while (t.window.getState().window.nextCursor !== null) {
      t.window.noteReader(id(t.held().at(-1)!));
      await t.window.loadOlder();
    }
    expect(t.held()).toContain(990);
  });
});

it("says when a page failed and loads it on the next try", async () => {
  const t = thread(120);
  await t.window.refresh();
  t.hold(Promise.reject({ code: "backend_unavailable" }));
  expect(await t.window.loadOlder()).toBe(true);
  expect(t.window.getState().older).toBe("error");
  expect(t.held()).toEqual(down(120, 71));
  await expect(t.window.refresh()).rejects.toEqual({ code: "backend_unavailable" });
  t.hold(null);
  await t.window.loadOlder();
  expect(t.window.getState().older).toBe("idle");
  expect(t.held()).toEqual(down(120, 21));
});
