import { afterEach, describe, expect, it, vi } from "vitest";

import { readCommandRecents, recordCommandRecent } from "../../app/command/recents";
import { dmDrafts, keepDmDraft } from "../messages/dmDrafts";
import { conversationStore } from "../messages/conversationStore";
import { dmSummaryStore } from "../messages/useDmSummaries";
import type { ChatKey } from "../groups/chatModel";
import { readChatPreferences, updateChatPreferences } from "../groups/chatPreferences";
import { purgeChatLockTraces, sourceIsLocked } from "./chatLockPurge";

const ACCOUNT = "a".repeat(64);
const PEER = "b".repeat(64);
const KEY = `dm:${PEER}` as ChatKey;

afterEach(() => {
  vi.unstubAllGlobals();
  conversationStore.setState({ accountId: null, entries: {} });
  dmSummaryStore.setState({ accountId: null, entries: {} });
  dmDrafts.clear();
});

function storage(): Storage {
  const items = new Map<string, string>();
  return {
    get length() { return items.size; },
    key: (index) => [...items.keys()][index] ?? null,
    getItem: (key) => items.get(key) ?? null,
    setItem: (key, value) => void items.set(key, value),
    removeItem: (key) => void items.delete(key),
    clear: () => items.clear(),
  };
}

describe("purging a locked chat's local traces", () => {
  it("drops its conversation, summary, draft, command recent and last chat", () => {
    const local = storage();
    vi.stubGlobal("localStorage", local);
    conversationStore.setState({
      accountId: ACCOUNT,
      entries: { [`${ACCOUNT}:${PEER}`]: { messages: [] } as never },
    });
    dmSummaryStore.setState({
      accountId: ACCOUNT,
      entries: { [PEER]: { peerAccountId: PEER, locked: true, preview: "MARKER" } as never },
    });
    keepDmDraft(`${ACCOUNT}:${PEER}`, "MARKER draft");
    recordCommandRecent(local, ACCOUNT, `message:${PEER}`, 1_000);
    updateChatPreferences(ACCOUNT, (prefs) => ({ ...prefs, lastChat: KEY }));

    purgeChatLockTraces(ACCOUNT, new Set([KEY]));

    expect(conversationStore.getState().entries[`${ACCOUNT}:${PEER}`]).toBeUndefined();
    expect(dmSummaryStore.getState().entries[PEER]).toBeUndefined();
    expect(dmDrafts.has(`${ACCOUNT}:${PEER}`)).toBe(false);
    expect(readCommandRecents(local, ACCOUNT).some((item) => item.destinationId === `message:${PEER}`)).toBe(false);
    expect(readChatPreferences(ACCOUNT).lastChat).toBeNull();
    expect(JSON.stringify({ ...conversationStore.getState(), ...dmSummaryStore.getState() })).not.toContain("MARKER");
  });

  it("keeps pins, archive and mute", () => {
    const local = storage();
    vi.stubGlobal("localStorage", local);
    updateChatPreferences(ACCOUNT, (prefs) => ({
      ...prefs, pinned: [KEY], archived: [KEY], muted: [KEY],
    }));
    purgeChatLockTraces(ACCOUNT, new Set([KEY]));
    expect(readChatPreferences(ACCOUNT)).toMatchObject({ pinned: [KEY], archived: [KEY], muted: [KEY] });
  });

  it("names a bell row's source as locked for a DM, a channel and an invite", () => {
    expect(sourceIsLocked({ type: "direct", peer: PEER, sequence: "1", createdAt: 1 }, new Set([KEY]))).toBe(true);
    expect(sourceIsLocked({ type: "channel", space: PEER, channel: "c", message: "m", createdAt: 1 }, new Set([KEY]))).toBe(false);
    expect(sourceIsLocked({ type: "call", peer: PEER, callId: "c", endedAt: 1, video: false }, new Set([KEY]))).toBe(true);
  });
});
