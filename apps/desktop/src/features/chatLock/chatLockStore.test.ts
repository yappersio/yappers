import { describe, expect, it } from "vitest";

import type { ChatLockStatus } from "../../bridge/chatLockBridge";
import { freshChatPreferences, orderedChats, type ChatRow } from "../groups/chatModel";
import { createChatLockStore, chatLockHiddenFor } from "./chatLockStore";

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

  it("hides a key while the session is closed and shows it again while the session is open", () => {
    const store = createChatLockStore();
    const key = `dm:${"c".repeat(64)}` as const;
    store.getState().applyStatus(status(1, { locked: [key] }));
    expect(chatLockHiddenFor(store.getState(), key)).toBe(true);
    store.getState().applySession({
      status: status(2, { locked: [key], sessionOpen: true }),
      chats: [key],
      entryHidden: false,
    });
    expect(chatLockHiddenFor(store.getState(), key)).toBe(false);
    store.getState().applyStatus(status(3, { locked: [key] }));
    expect(chatLockHiddenFor(store.getState(), key)).toBe(true);
  });
});
