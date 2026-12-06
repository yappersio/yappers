import { describe, expect, it, vi } from "vitest";

import type { ScopedMessage } from "../../../bridge/scopedMessageDto";

import { announceThreadReaction, listenThreadReactions } from "./threadReactionPatches";
import { applyReactionToggles } from "./useScopedThreadData";

const message = (messageId: string, reactions: ScopedMessage["reactions"] = []) =>
  ({ messageId, reactions }) as unknown as ScopedMessage;
const patch = (messageId: string, emoji: string, present: boolean) =>
  ({ spaceId: "s", channelId: "c", messageId, emoji, present });

describe("thread reaction toggles", () => {
  it("lays the reader's toggles over only the message they name, in order", () => {
    const shown = applyReactionToggles(
      [message("a"), message("b", [{ emoji: "👍", count: 2, reactedByMe: true }])],
      [patch("a", "🔥", true), patch("b", "👍", false)],
    );
    expect(shown[0]?.reactions).toEqual([{ emoji: "🔥", count: 1, reactedByMe: true }]);
    expect(shown[1]?.reactions).toEqual([{ emoji: "👍", count: 1, reactedByMe: false }]);
  });

  it("returns the same list when nothing is toggled", () => {
    const list = [message("a")];
    expect(applyReactionToggles(list, [])).toBe(list);
  });

  it("announces to listeners until they stop", () => {
    const seen = vi.fn();
    const stop = listenThreadReactions(seen);
    announceThreadReaction(patch("a", "🔥", true));
    stop();
    announceThreadReaction(patch("a", "🔥", false));
    expect(seen).toHaveBeenCalledTimes(1);
  });
});
