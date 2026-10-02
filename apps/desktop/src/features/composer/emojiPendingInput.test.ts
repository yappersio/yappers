import { describe, expect, it } from "vitest";

import { createPendingEmojiInput, type EmojiInputSnapshot } from "./emojiPendingInput";

const current = (): EmojiInputSnapshot => ({ value: ":joy:", start: 5, end: 5, context: "dm:a",
  focused: true, enabled: true, composing: false });
describe("lazy emoji input ownership", () => {
  it("accepts a current typed token once and never edits it twice", () => {
    const input = createPendingEmojiInput();
    const ticket = input.begin(":joy:", 5, "dm:a");
    expect(input.consume(ticket, current())).toBe(true);
    expect(input.consume(ticket, current())).toBe(false);
  });
  it("rejects changed text, caret, range, context, focus, read-only state and IME", () => {
    for (const change of [{ value: ":joy: next" }, { start: 3 }, { end: 2 }, { context: "dm:b" },
      { focused: false }, { enabled: false }, { composing: true }]) {
      const input = createPendingEmojiInput();
      const ticket = input.begin(":joy:", 5, "dm:a");
      expect(input.consume(ticket, { ...current(), ...change }), JSON.stringify(change)).toBe(false);
    }
  });
  it("keeps a newer input request when an older lazy load returns late", () => {
    const input = createPendingEmojiInput();
    const old = input.begin(":joy:", 5, "dm:a");
    const recent = input.begin(":joy:", 5, "dm:a");
    expect(input.consume(old, current())).toBe(false);
    expect(input.consume(recent, current())).toBe(true);
  });
  it("cancels Escape or navigation even if the input later returns to identical text", () => {
    const input = createPendingEmojiInput();
    const ticket = input.begin(":joy:", 5, "dm:a");
    input.cancel();
    expect(input.consume(ticket, current())).toBe(false);
  });
});
