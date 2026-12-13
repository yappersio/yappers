import { describe, expect, it } from "vitest";
import { INITIAL_STICK, stickOnAppend, stickOnScroll, tailGrowth } from "../stickToBottom";
import { readingPosition, rememberPosition, restoredTop } from "./readingPosition";

const metrics = { scrollTop: 0, clientHeight: 500, scrollHeight: 3500 };
const away = stickOnScroll({ ...INITIAL_STICK, lastTop: 3000 }, { ...metrics, scrollTop: 850 });
const position = { stick: away, anchor: { row: "r", group: "g", fromEnd: 4 }, offset: -12,
  tail: { key: "end", count: 1 }, hasNewer: false };

describe("timeline history replacement", () => {
  it("follows the new bottom after a zero-height mount and a re-keyed tail", () => {
    const pinned = stickOnAppend(INITIAL_STICK, { own: false, fromOthers: 1 });
    expect(pinned.follow).toBe(true);
    expect(restoredTop({ ...metrics, clientHeight: 0 }, 2, pinned.state, null)).toBeNull();
    expect(restoredTop({ ...metrics, scrollHeight: 0 }, 2, pinned.state, null)).toBeNull();
    expect(restoredTop(metrics, 2, pinned.state, null)).toBe(3000);
  });

  it("keeps the row and counts arrivals across an empty history and remount", () => {
    rememberPosition("dm:a:b", position);
    expect(readingPosition("dm:a:c")).toBeUndefined();
    const saved = readingPosition("dm:a:b")!;
    expect(restoredTop(metrics, 0, saved.stick, null)).toBeNull();
    expect(restoredTop({ ...metrics, scrollHeight: 500 }, 1, saved.stick, null)).toBeNull();
    const growth = tailGrowth(saved.tail, ["end", "new"], { keyOf: String, countOf: () => 1, isOwn: () => false });
    const { state, follow } = stickOnAppend(saved.stick, growth);
    expect(follow).toBe(false);
    expect(state.unseen).toBe(1);
    expect(saved.offset).toBe(-12);
    expect(restoredTop(metrics, 2, state, 900 - saved.offset!)).toBe(912);
    expect(restoredTop(metrics, 2, state, null)).toBe(850);
    rememberPosition("dm:a:b", { ...position, stick: INITIAL_STICK });
    expect(readingPosition("dm:a:b")).toBeUndefined();
  });
});
