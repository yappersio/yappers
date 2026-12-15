import { afterEach, describe, expect, it, vi } from "vitest";

import { useSlot } from "../../test/scopedStorage";
import type { ChatKey } from "../groups/chatModel";

vi.mock("../../bridge/notificationBridge", () => ({
  clearSystemNotifications: vi.fn(() => Promise.resolve()),
}));

const ACCOUNT = "a".repeat(64);
const PEER = "b".repeat(64);
const KEY = `dm:${PEER}` as ChatKey;
const SLOT = "0123456789abcdef";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

/** Opens the account's storage and loads the purge with fresh stores over it. */
async function load() {
  useSlot(SLOT);
  vi.resetModules();
  const [recents, drafts, draftKeys, conversations, summaries, preferences, purge, scoped] = await Promise.all([
    import("../../app/command/recents"),
    import("../composer/conversationDrafts"),
    import("../messages/dmDrafts"),
    import("../messages/conversationStore"),
    import("../messages/useDmSummaries"),
    import("../groups/chatPreferences"),
    import("./chatLockPurge"),
    import("../../shared/storage/scopedStorage"),
  ]);
  return {
    ...recents, ...drafts, ...draftKeys, ...conversations, ...summaries, ...preferences, ...purge,
    accountStorage: scoped.accountStorage,
  };
}

describe("purging a locked chat's local traces", () => {
  it("drops its conversation, summary, draft, command recent and last chat", async () => {
    const {
      accountStorage, conversationDrafts, conversationStore, dmDraftKey, dmSummaryStore, purgeChatLockTraces,
      readChatPreferences, readCommandRecents, recordCommandRecent, updateChatPreferences,
    } = await load();
    conversationStore.setState({
      accountId: ACCOUNT,
      entries: { [`${ACCOUNT}:${PEER}`]: { messages: [] } as never },
    });
    dmSummaryStore.setState({
      accountId: ACCOUNT,
      entries: { [PEER]: { peerAccountId: PEER, locked: true, preview: "MARKER" } as never },
    });
    conversationDrafts.type(dmDraftKey(`${ACCOUNT}:${PEER}`), "MARKER draft");
    recordCommandRecent(accountStorage, ACCOUNT, `message:${PEER}`, 1_000);
    updateChatPreferences(ACCOUNT, (prefs) => ({ ...prefs, lastChat: KEY }));

    purgeChatLockTraces(ACCOUNT, new Set([KEY]));

    expect(conversationStore.getState().entries[`${ACCOUNT}:${PEER}`]).toBeUndefined();
    expect(dmSummaryStore.getState().entries[PEER]).toBeUndefined();
    expect(conversationDrafts.read(dmDraftKey(`${ACCOUNT}:${PEER}`)).text).toBe("");
    expect(readCommandRecents(accountStorage, ACCOUNT).some((item) => item.destinationId === `message:${PEER}`)).toBe(false);
    expect(readChatPreferences(ACCOUNT).lastChat).toBeNull();
    expect(JSON.stringify({ ...conversationStore.getState(), ...dmSummaryStore.getState() })).not.toContain("MARKER");
  });

  it("retracts the delivered notices of a locked direct chat", async () => {
    const { purgeChatLockTraces } = await load();
    const { clearSystemNotifications } = await import("../../bridge/notificationBridge");
    purgeChatLockTraces(ACCOUNT, new Set([KEY]));
    expect(clearSystemNotifications).toHaveBeenCalledWith({
      accountId: ACCOUNT,
      target: { kind: "direct", peerAccountId: PEER },
    });
  });

  it("keeps pins, archive and mute", async () => {
    const { purgeChatLockTraces, readChatPreferences, updateChatPreferences } = await load();
    updateChatPreferences(ACCOUNT, (prefs) => ({
      ...prefs, pinned: [KEY], archived: [KEY], muted: [KEY],
    }));
    purgeChatLockTraces(ACCOUNT, new Set([KEY]));
    expect(readChatPreferences(ACCOUNT)).toMatchObject({ pinned: [KEY], archived: [KEY], muted: [KEY] });
  });

  it("names a bell row's source as locked for a DM, a channel and an invite", async () => {
    const { sourceIsLocked } = await load();
    expect(sourceIsLocked({ type: "direct", peer: PEER, sequence: "1", createdAt: 1 }, new Set([KEY]))).toBe(true);
    expect(sourceIsLocked({ type: "channel", space: PEER, channel: "c", message: "m", createdAt: 1 }, new Set([KEY]))).toBe(false);
    expect(sourceIsLocked({ type: "call", peer: PEER, callId: "c", endedAt: 1, video: false }, new Set([KEY]))).toBe(true);
  });
});
