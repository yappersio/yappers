import { describe, expect, it } from "vitest";

import type { ConversationMessageSnapshot } from "../../bridge/backend";
import {
  isEmojiOnlyMessage,
  messageGroupPosition,
} from "./messagePresentation";

describe("message presentation", () => {
  it("groups only consecutive same-direction messages in the time window", () => {
    const messages = [
      fixture("1", "incoming", 0),
      fixture("2", "incoming", 1_000),
      fixture("3", "incoming", 2_000),
      fixture("4", "outgoing", 3_000),
      fixture("5", "outgoing", 400_000),
    ];
    expect(messages.map((_, index) => messageGroupPosition(messages, index)))
      .toEqual(["start", "middle", "end", "single", "single"]);
  });

  it("recognizes pictographic-only content without treating normal text as emoji", () => {
    expect(isEmojiOnlyMessage("🫶🏽 🌊")).toBe(true);
    expect(isEmojiOnlyMessage("hello 🫶🏽")).toBe(false);
    expect(isEmojiOnlyMessage("")).toBe(false);
  });
});

function fixture(
  deliveryId: string,
  direction: "incoming" | "outgoing",
  createdAtMs: number,
): ConversationMessageSnapshot {
  return {
    archiveSeq: deliveryId,
    deliveryId,
    packetId: `packet-${deliveryId}`,
    peerAccountId: "b".repeat(64),
    direction,
    text: deliveryId,
    createdAtMs,
    admittedAtMs: createdAtMs,
  };
}
