import { describe, expect, it } from "vitest";

import { applyPendingReactions, changedReactions, sendReactionToggles } from "./dmReactionDebounce";

describe("DM reaction debounce", () => {
  const chips = [{ emoji: "👍", count: 2, reactedByMe: false }];

  it("shows pending toggles over the archived chips", () => {
    const pending = new Map([
      ["👍", { initial: false, latest: true }],
      ["🎉", { initial: false, latest: true }],
    ]);
    expect(applyPendingReactions(chips, pending)).toEqual([
      { emoji: "👍", count: 3, reactedByMe: true },
      { emoji: "🎉", count: 1, reactedByMe: true },
    ]);
  });

  it("sends nothing for a toggle that ends where it began", () => {
    const pending = new Map([
      ["👍", { initial: false, latest: false }],
      ["🎉", { initial: false, latest: true }],
    ]);
    expect(changedReactions(pending)).toEqual([["🎉", true]]);
  });

  it("sends every toggle of a window in order, also after one failed (G2-01)", async () => {
    const sent: [string, boolean][] = [];
    const failure = { code: "dm_reaction_failed" };
    const outcome = await sendReactionToggles([["👍", false], ["🎉", false], ["❤️", true]], async (emoji, present) => {
      sent.push([emoji, present]);
      if (emoji === "👍") throw failure;
      return { outboxPending: emoji === "❤️" };
    });
    expect(sent).toEqual([["👍", false], ["🎉", false], ["❤️", true]]);
    expect(outcome).toEqual({ queued: true, failed: true, error: failure });
  });

  it("reports a window that went out cleanly", async () => {
    expect(await sendReactionToggles([["👍", true], ["🎉", true]], async () => ({ outboxPending: false })))
      .toEqual({ queued: false, failed: false, error: undefined });
  });
});
