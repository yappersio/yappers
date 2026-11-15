import { describe, expect, it } from "vitest";

import type { ConversationMessageSnapshot } from "../../bridge/backend";

import { isPinLineGroup, mergePinLines, pinLinesOf, pinMenuLabel } from "./pinTimeline";

function message(
  deliveryId: string,
  pinnedAtMs: number | undefined,
  pinnedByMe = false,
): ConversationMessageSnapshot {
  return { deliveryId, pinned: true, pinnedAtMs, pinnedByMe } as unknown as ConversationMessageSnapshot;
}

describe("pin timeline lines", () => {
  it("draws one line per pinned message at the newest pin time", () => {
    const lines = pinLinesOf([message("b", 2_000, true), message("a", 1_000)]);
    expect(lines.map((line) => [line.key, line.startedAtMs, line.pinnedByMe])).toEqual([
      ["pin:a:1000", 1_000, false],
      ["pin:b:2000", 2_000, true],
    ]);
  });

  it("adds no line for a pinned message whose pin time is unknown", () => {
    expect(pinLinesOf([message("a", undefined)])).toEqual([]);
  });

  it("places a line before the first message group that started after it", () => {
    const groups = [
      { key: "old", startedAtMs: 1_000 },
      { key: "new", startedAtMs: 3_000 },
    ];
    const merged = mergePinLines(
      groups,
      pinLinesOf([message("a", 2_000)]),
      false,
    );
    expect(merged.map((group) => group.key)).toEqual(["old", "pin:a:2000", "new"]);
    expect(isPinLineGroup(merged[1]!)).toBe(true);
  });

  it("offers unpin on a pinned message and pin otherwise", () => {
    const copy = { pinMessage: "Pin message", unpinMessage: "Unpin message" };
    expect(pinMenuLabel(true, copy)).toBe("Unpin message");
    expect(pinMenuLabel(false, copy)).toBe("Pin message");
  });

  it("waits with a line from before the oldest loaded message", () => {
    const groups = [{ key: "new", startedAtMs: 3_000 }];
    expect(
      mergePinLines(groups, pinLinesOf([message("a", 2_000)]), true).map((group) => group.key),
    ).toEqual(["new"]);
  });
});
