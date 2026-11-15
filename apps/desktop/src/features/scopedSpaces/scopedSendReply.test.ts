import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedSendMessage } from "../../bridge/scopedMessagesBridge";
import { createSendQueue } from "../../state/sendQueue";
import type { ComposerReply } from "../composer/replyModel";

import {
  pendingScopedMessage,
  scopedSendDependencies,
  scopedSendKey,
  sendScoped,
  type ScopedSendTarget,
} from "./scopedSendQueue";

vi.mock("../../bridge/scopedMessagesBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/scopedMessagesBridge")>()),
  scopedSendMessage: vi.fn(),
}));
vi.mock("./scopedChannelMessagesQuery", () => ({
  loadScopedChannelMessages: vi.fn(),
  loadOlderScopedChannelMessages: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const SELF = "c".repeat(64);
const AIKO = "d".repeat(64);
const TARGET: ScopedSendTarget = { spaceId: SPACE_ID, channelId: CHANNEL_ID };
const REPLY: ComposerReply = {
  targetId: "e".repeat(64),
  authorAccountId: AIKO,
  authorName: "Aiko",
  own: false,
  excerpt: "See you at noon",
  hasAttachments: false,
};

function sent(id: string) {
  return { messageId: id.repeat(64), operationId: id.repeat(64) };
}

/** Lets the queue's loop run past its awaits. */
async function settle() {
  for (let round = 0; round < 8; round += 1) await Promise.resolve();
}

beforeEach(() => {
  vi.mocked(scopedSendMessage).mockReset();
});

describe("a channel message that answers another (test round 1, T20)", () => {
  it("is sent with the create operation id of the message it answers", async () => {
    vi.mocked(scopedSendMessage).mockResolvedValue(sent("1"));
    await sendScoped({ ...TARGET, replyTo: REPLY }, "yes, noon");
    expect(scopedSendMessage).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, "yes, noon", REPLY.targetId, [], [], null);
  });

  it("is sent as no answer without one, as it always was", async () => {
    vi.mocked(scopedSendMessage).mockResolvedValue(sent("1"));
    await sendScoped(TARGET, "hello");
    expect(scopedSendMessage).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, "hello", null, [], [], null);
  });

  it("keeps its answer through the queue, in its place among the other messages, and through a retry", async () => {
    vi.mocked(scopedSendMessage)
      .mockRejectedValueOnce({ code: "scoped_network_unavailable" })
      .mockResolvedValue(sent("2"));
    const queue = createSendQueue(scopedSendDependencies(sendScoped, vi.fn()));
    const answer = queue.enqueue({ ...TARGET, replyTo: REPLY }, "yes, noon");
    queue.enqueue(TARGET, "and bring the map");
    await settle();
    // The failed answer blocks what follows, so the order holds.
    expect(vi.mocked(scopedSendMessage).mock.calls).toHaveLength(1);
    expect(queue.store.getState().status[answer]?.state).toBe("failed");

    queue.retry(answer);
    await settle();
    expect(vi.mocked(scopedSendMessage).mock.calls.map((call) => [call[2], call[3]])).toEqual([
      ["yes, noon", REPLY.targetId],
      ["yes, noon", REPLY.targetId],
      ["and bring the map", null],
    ]);
    expect(queue.store.getState().rows[scopedSendKey(SPACE_ID, CHANNEL_ID)]).toHaveLength(2);
  });

  it("shows the pending row quoting the message it answers, as the confirmed one will", () => {
    const row = {
      localId: "local-1",
      requestId: null,
      key: scopedSendKey(SPACE_ID, CHANNEL_ID),
      target: { ...TARGET, replyTo: REPLY },
      text: "yes, noon",
      createdAtMs: 5,
    };
    expect(pendingScopedMessage(row, SELF).replyTo).toEqual({
      targetOperationId: REPLY.targetId,
      state: "available",
      authorAccountId: AIKO,
      authorDisplayName: "Aiko",
      excerpt: "See you at noon",
      hasAttachments: false,
      mentionsReader: false,
    });
    expect(pendingScopedMessage({ ...row, target: TARGET }, SELF).replyTo).toBeNull();
  });

  it("quotes the reader's own message without a name of its own to show", () => {
    const own: ComposerReply = { ...REPLY, authorAccountId: SELF, authorName: "", own: true };
    const row = {
      localId: "local-2",
      requestId: null,
      key: scopedSendKey(SPACE_ID, CHANNEL_ID),
      target: { ...TARGET, replyTo: own },
      text: "correction",
      createdAtMs: 6,
    };
    expect(pendingScopedMessage(row, SELF).replyTo).toMatchObject({
      authorAccountId: SELF,
      authorDisplayName: null,
    });
  });
});
