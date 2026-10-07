import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedChannelMessages, type ScopedMessagePageResponse } from "../../bridge/scopedMessagesBridge";
import { scopedSpaceChannels } from "../../bridge/scopedSpacesBridge";

import { triggerScopedRouteFetches } from "./scopedRouteQuerySync";
import { scopedChannelMessagesKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedSpacesBridge", () => ({
  scopedListSpaces: vi.fn(),
  scopedCreateSpace: vi.fn(),
  scopedSpaceChannels: vi.fn(),
  scopedCreateChannel: vi.fn(),
  scopedSpaceMembersPage: vi.fn(),
}));

vi.mock("../../bridge/scopedMessagesBridge", () => ({
  scopedChannelMessages: vi.fn(),
  scopedSendMessage: vi.fn(),
  scopedEditMessage: vi.fn(),
  scopedDeleteMessage: vi.fn(),
  scopedMarkChannelRead: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_A = "b".repeat(64);
const CHANNEL_B = "c".repeat(64);

function message(byte: string) {
  return {
    messageId: byte.repeat(64),
    createOperationId: byte.repeat(64),
    authorAccountId: byte.repeat(64),
    authorDeviceId: byte.repeat(64),
    createdAtMs: 1,
    edited: false,
    content: { kind: "deleted" as const },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
  };
}

beforeEach(() => {
  vi.mocked(scopedSpaceChannels).mockReset();
  vi.mocked(scopedChannelMessages).mockReset();
});

describe("triggerScopedRouteFetches", () => {
  it("fetches nothing for an unselected or invalid route", () => {
    const store = createScopedSpaceQueryStore();
    triggerScopedRouteFetches(store, { kind: "none" });
    triggerScopedRouteFetches(store, { kind: "invalid" });
    expect(scopedSpaceChannels).not.toHaveBeenCalled();
    expect(scopedChannelMessages).not.toHaveBeenCalled();
  });

  it("loads only the Space's channels when just the Space is selected", () => {
    vi.mocked(scopedSpaceChannels).mockResolvedValue({ channels: [], categories: [] });
    const store = createScopedSpaceQueryStore();
    triggerScopedRouteFetches(store, { kind: "space", spaceId: SPACE_ID });
    expect(scopedSpaceChannels).toHaveBeenCalledWith(SPACE_ID);
    expect(scopedChannelMessages).not.toHaveBeenCalled();
  });

  it("selecting a channel loads its newest message page (and the Space's channels)", () => {
    vi.mocked(scopedSpaceChannels).mockResolvedValue({ channels: [], categories: [] });
    vi.mocked(scopedChannelMessages).mockResolvedValue({ messages: [], nextCursor: null });
    const store = createScopedSpaceQueryStore();

    triggerScopedRouteFetches(store, {
      kind: "channel",
      spaceId: SPACE_ID,
      channelId: CHANNEL_A,
    });

    expect(scopedSpaceChannels).toHaveBeenCalledWith(SPACE_ID);
    expect(scopedChannelMessages).toHaveBeenCalledWith(SPACE_ID, CHANNEL_A, null, 50);
  });

  it("a late response for a previously selected channel does not overwrite the newly selected channel's entry", async () => {
    vi.mocked(scopedSpaceChannels).mockResolvedValue({ channels: [], categories: [] });
    let resolveChannelA!: (value: ScopedMessagePageResponse) => void;
    vi.mocked(scopedChannelMessages).mockImplementation((_spaceId, channelId) => {
      if (channelId === CHANNEL_A) {
        return new Promise<ScopedMessagePageResponse>((resolve) => {
          resolveChannelA = resolve;
        });
      }
      return Promise.resolve({ messages: [message("b")], nextCursor: null });
    });

    const store = createScopedSpaceQueryStore();
    const keyA = scopedChannelMessagesKey(SPACE_ID, CHANNEL_A);
    const keyB = scopedChannelMessagesKey(SPACE_ID, CHANNEL_B);

    // Select channel A -- its fetch is left hanging.
    triggerScopedRouteFetches(store, { kind: "channel", spaceId: SPACE_ID, channelId: CHANNEL_A });
    // Navigate to channel B before A's fetch ever resolves.
    triggerScopedRouteFetches(store, { kind: "channel", spaceId: SPACE_ID, channelId: CHANNEL_B });
    await Promise.resolve();
    await Promise.resolve();

    expect(store.getState().entries[keyB]?.status).toBe("ready");
    const beforeLateResponse = store.getState().entries[keyB];

    // A's slow response now arrives.
    resolveChannelA({ messages: [], nextCursor: null });
    await Promise.resolve();
    await Promise.resolve();

    // Channel B's own entry is byte-for-byte unaffected by A's late response.
    expect(store.getState().entries[keyB]).toBe(beforeLateResponse);
    // Channel A's own entry did settle, in its own slot.
    expect(store.getState().entries[keyA]?.status).toBe("ready");
  });
});
