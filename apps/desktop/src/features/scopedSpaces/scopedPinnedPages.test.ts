import { describe, expect, it } from "vitest";

import { appendPinnedPage, pinnedListView, pinnedPageGate } from "./scopedPinnedPages";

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

describe("the older-page gate", () => {
  it("reads a cursor once while its read is out, so a double click sends one request", () => {
    const gate = pinnedPageGate();
    expect(gate.begin("cursor-1")).toBe(true);
    expect(gate.begin("cursor-1")).toBe(false);
    expect(gate.begin("cursor-1")).toBe(false);
  });

  it("lets the cursor be read again once its read ends, for Retry after a failed page", () => {
    const gate = pinnedPageGate();
    expect(gate.begin("cursor-1")).toBe(true);
    gate.end("cursor-1");
    expect(gate.begin("cursor-1")).toBe(true);
  });

  it("reads the next cursor after a page lands, and an old read's end leaves a newer one out", () => {
    const gate = pinnedPageGate();
    expect(gate.begin("cursor-1")).toBe(true);
    // A fresh list asks for its own cursor while the old read is still out.
    expect(gate.begin("cursor-2")).toBe(true);
    gate.end("cursor-1");
    expect(gate.begin("cursor-2")).toBe(false);
    gate.end("cursor-2");
    expect(gate.begin("cursor-2")).toBe(true);
  });
});
