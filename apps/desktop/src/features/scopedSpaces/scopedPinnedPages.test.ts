import { describe, expect, it } from "vitest";

import { appendPinnedPage, pinnedListView } from "./scopedPinnedPages";

const pin = (messageId: string) => ({ messageId });

describe("pinned pages", () => {
  it("appends an older page and takes its cursor", () => {
    const first = { messages: [pin("c"), pin("b")], nextCursor: "cursor-1" };
    const next = appendPinnedPage(first, { messages: [pin("a")], nextCursor: null });
    expect(next.messages.map((message) => message.messageId)).toEqual(["c", "b", "a"]);
    expect(next.nextCursor).toBeNull();
  });

  it("lists a message once when a page repeats it", () => {
    const first = { messages: [pin("c"), pin("b")], nextCursor: "cursor-1" };
    const next = appendPinnedPage(first, { messages: [pin("b"), pin("a")], nextCursor: "cursor-2" });
    expect(next.messages.map((message) => message.messageId)).toEqual(["c", "b", "a"]);
    expect(next.nextCursor).toBe("cursor-2");
  });
});

describe("the pinned list's view (R6-I-07)", () => {
  it("offers More after an empty first page that has a cursor, and no empty state", () => {
    expect(pinnedListView({ messages: [], nextCursor: "cursor-1" })).toEqual({ more: true, empty: false });
  });

  it("shows the empty state only once no older page is left", () => {
    expect(pinnedListView({ messages: [], nextCursor: null })).toEqual({ more: false, empty: true });
    expect(pinnedListView({ messages: [pin("a")], nextCursor: null })).toEqual({ more: false, empty: false });
    expect(pinnedListView({ messages: [pin("b")], nextCursor: "cursor-1" })).toEqual({ more: true, empty: false });
  });

  it("reaches the older pins behind an empty page, and keeps More over another", () => {
    const first = { messages: [], nextCursor: "cursor-1" };
    const hidden = appendPinnedPage(first, { messages: [], nextCursor: "cursor-2" });
    expect(pinnedListView(hidden)).toEqual({ more: true, empty: false });
    const older = appendPinnedPage(hidden, { messages: [pin("a")], nextCursor: null });
    expect(older.messages.map((message) => message.messageId)).toEqual(["a"]);
    expect(pinnedListView(older)).toEqual({ more: false, empty: false });
    // Every page held from this reader: the list ends empty.
    expect(pinnedListView(appendPinnedPage(hidden, { messages: [], nextCursor: null }))).toEqual({
      more: false,
      empty: true,
    });
  });
});
