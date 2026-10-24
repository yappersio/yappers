import { describe, expect, it } from "vitest";

import { appendPinnedPage } from "./scopedPinnedPages";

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
