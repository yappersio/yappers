import { describe, expect, it } from "vitest";

import type { ChatLockStatus } from "../../bridge/chatLockBridge";
import { freshChatPreferences, orderedChats, type ChatRow } from "../groups/chatModel";
import { createChatLockStore } from "./chatLockStore";

function status(seq: number, overrides: Partial<ChatLockStatus> = {}): ChatLockStatus {
  return {
    canLock: true, deviceAuth: false, appPassword: true, entryVisible: true,
    entryUnread: 2, codeSet: false, locked: [], sessionOpen: false, seq, ...overrides,
  };
}

describe("the chat-lock store", () => {
  it("keeps the newest status by seq and clears the session when it closes", () => {
    const store = createChatLockStore();
    store.getState().applyStatus(status(2));
    store.getState().applySession({
      status: status(3, { sessionOpen: true, entryUnread: null }),
      chats: [`dm:${"a".repeat(64)}`],
      entryHidden: true,
    });
    expect(store.getState().session?.chats).toHaveLength(1);
    store.getState().applyStatus(status(4));
    expect(store.getState().status?.seq).toBe(4);
    expect(store.getState().session).toBeNull();
    store.getState().applyStatus(status(1));
    expect(store.getState().status?.seq).toBe(4);
  });

  it("leaves a key named by the status out before its summary loads", () => {
    const store = createChatLockStore();
    const key = `dm:${"b".repeat(64)}` as const;
    store.getState().applyStatus(status(1, { locked: [key] }));
    const row: ChatRow = {
      key, name: "Hidden", preview: "secret", updatedAt: 1, unread: 0, partial: false,
    };
    const listed = orderedChats(
      [row], freshChatPreferences(), "", false,
      { lockedKeys: new Set(store.getState().status!.locked) },
    );
    expect(listed).toEqual([]);
  });
});
