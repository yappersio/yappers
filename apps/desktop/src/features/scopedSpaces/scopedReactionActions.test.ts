import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import {
  scopedChannelMessages,
  scopedPinMessage,
  scopedSetReaction,
  scopedUnpinMessage,
} from "../../bridge/scopedMessagesBridge";
import { scopedSpaceChannels } from "../../bridge/scopedSpacesBridge";

import { setScopedPinAction, setScopedReactionAction } from "./scopedReactionActions";
import { scopedChannelMessagesKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore, type ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedMessagesBridge", () => ({
  scopedChannelMessages: vi.fn(),
  scopedSetReaction: vi.fn(),
  scopedPinMessage: vi.fn(),
  scopedUnpinMessage: vi.fn(),
}));

vi.mock("../../bridge/scopedSpacesBridge", () => ({
  scopedSpaceChannels: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const MESSAGE_ID = "c".repeat(64);
const FIRE = String.fromCodePoint(0x1f525);

function message(overrides: Partial<ScopedMessage> = {}): ScopedMessage {
  return {
    messageId: MESSAGE_ID,
    createOperationId: MESSAGE_ID,
    authorAccountId: "d".repeat(64),
    authorDeviceId: "e".repeat(64),
    createdAtMs: 1,
    edited: false,
    content: { kind: "available", text: "hi", attachments: [] },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
    ...overrides,
  };
}

function seed(store: ScopedSpaceQueryStore, cached: ScopedMessage): void {
  store.getState().replace(scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID), {
    kind: "messages",
    spaceId: SPACE_ID,
    channelId: CHANNEL_ID,
    status: "ready",
    messages: [cached],
    nextCursor: null,
    requestGeneration: 0,
    errorCode: null,
  });
}

function cachedReactions(store: ScopedSpaceQueryStore) {
  const entry = store.getState().entries[scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID)];
  return entry?.kind === "messages" ? entry.messages[0]?.reactions : undefined;
}

function deferred<T>() {
  let resolve: (value: T) => void = () => undefined;
  const promise = new Promise<T>((settle) => {
    resolve = settle;
  });
  return { promise, resolve };
}

describe("setScopedReactionAction", () => {
  let store: ScopedSpaceQueryStore;

  beforeEach(() => {
    vi.mocked(scopedChannelMessages).mockReset();
    vi.mocked(scopedSetReaction).mockReset();
    store = createScopedSpaceQueryStore();
  });

  it("shows the reaction before the backend answers, then takes the refetched page", async () => {
    seed(store, message());
    const answer = deferred<{ operationId: string }>();
    vi.mocked(scopedSetReaction).mockReturnValue(answer.promise);
    const confirmed = message({ reactions: [{ emoji: FIRE, count: 3, reactedByMe: true }] });
    vi.mocked(scopedChannelMessages).mockResolvedValue({ messages: [confirmed], nextCursor: null });

    const done = setScopedReactionAction(store, SPACE_ID, CHANNEL_ID, MESSAGE_ID, FIRE, true);
    expect(cachedReactions(store)).toEqual([{ emoji: FIRE, count: 1, reactedByMe: true }]);
    answer.resolve({ operationId: "f".repeat(64) });
    expect(await done).toEqual({ ok: true });
    expect(scopedSetReaction).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, MESSAGE_ID, FIRE, true);
    expect(cachedReactions(store)).toEqual([{ emoji: FIRE, count: 3, reactedByMe: true }]);
  });

  it("rolls the toggle back when the backend refuses, and reports the code", async () => {
    seed(store, message({ reactions: [{ emoji: FIRE, count: 2, reactedByMe: true }] }));
    vi.mocked(scopedSetReaction).mockRejectedValue({ code: "scoped_rejected" });

    const result = await setScopedReactionAction(store, SPACE_ID, CHANNEL_ID, MESSAGE_ID, FIRE, false);
    expect(result).toEqual({ ok: false, errorCode: "scoped_rejected" });
    expect(cachedReactions(store)).toEqual([{ emoji: FIRE, count: 2, reactedByMe: true }]);
    expect(scopedChannelMessages).not.toHaveBeenCalled();
  });
});

describe("setScopedPinAction", () => {
  let store: ScopedSpaceQueryStore;

  beforeEach(() => {
    vi.mocked(scopedChannelMessages).mockReset().mockResolvedValue({ messages: [], nextCursor: null });
    vi.mocked(scopedPinMessage).mockReset();
    vi.mocked(scopedUnpinMessage).mockReset();
    vi.mocked(scopedSpaceChannels).mockReset().mockResolvedValue({ channels: [], categories: [] });
    store = createScopedSpaceQueryStore();
  });

  it("changes nothing before the backend confirms, then refetches the page and the channels", async () => {
    seed(store, message());
    vi.mocked(scopedPinMessage).mockResolvedValue({ operationId: "f".repeat(64) });
    expect(await setScopedPinAction(store, SPACE_ID, CHANNEL_ID, MESSAGE_ID, true)).toEqual({ ok: true });
    expect(scopedPinMessage).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, MESSAGE_ID);
    expect(scopedChannelMessages).toHaveBeenCalled();
    expect(scopedSpaceChannels).toHaveBeenCalledWith(SPACE_ID);
  });

  it("unpins, and reports a refusal without refetching", async () => {
    vi.mocked(scopedUnpinMessage).mockRejectedValue({ code: "scoped_rejected" });
    expect(await setScopedPinAction(store, SPACE_ID, CHANNEL_ID, MESSAGE_ID, false)).toEqual({
      ok: false,
      errorCode: "scoped_rejected",
    });
    expect(scopedChannelMessages).not.toHaveBeenCalled();
  });
});
