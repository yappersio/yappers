import { describe, expect, it } from "vitest";

import type { ChatKey } from "../groups/chatModel";
import { chatLockRouteKeepsSession } from "./chatLockRuntime";

const DM = `dm:${"a".repeat(64)}` as const;
const GROUP = `group:${"b".repeat(64)}` as const;
const KEYS: ReadonlySet<ChatKey> = new Set([DM, GROUP]);

describe("the chat-lock route model", () => {
  it("keeps the session on the Locked list and a locked chat, and closes it elsewhere", () => {
    const list = "/messages/classic";
    expect(chatLockRouteKeepsSession(list, true, KEYS)).toBe(true);
    expect(chatLockRouteKeepsSession(list, false, KEYS)).toBe(false);
    expect(chatLockRouteKeepsSession(`/messages/classic/${DM.slice(3)}`, false, KEYS)).toBe(true);
    expect(chatLockRouteKeepsSession(`/messages/groups/${GROUP.slice(6)}`, false, KEYS)).toBe(true);
    expect(chatLockRouteKeepsSession("/settings/privacy", true, KEYS)).toBe(false);
  });
});
