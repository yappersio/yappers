import { afterEach, describe, expect, it, vi } from "vitest";

import { useSlot } from "../../test/scopedStorage";
import type { ChatKey } from "../groups/chatModel";

vi.mock("../../bridge/notificationBridge", () => ({
  clearSystemNotifications: vi.fn(() => Promise.resolve()),
}));
vi.mock("../../bridge/dmAttachmentsBridge", () => ({
  pickDmAttachments: vi.fn(),
  discardDmAttachmentSelection: vi.fn(() => Promise.resolve({ discarded: true })),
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

  it("drops the drafts, replies and attachment trays of exactly the locked chats, and what a late picker brings", async () => {
    const { conversationDrafts, dmDraftKey, purgeChatLockTraces } = await load();
    const [{ composerReplies }, { dmTray, dmTrayKey }, queue, bridge] = await Promise.all([
      import("../composer/replyStore"),
      import("../messages/dmTrayStore"),
      import("../scopedSpaces/scopedSendQueue"),
      import("../../bridge/dmAttachmentsBridge"),
    ]);
    const OTHER = "e".repeat(64), GROUP = "9".repeat(64), OTHER_GROUP = "8".repeat(64), CHANNEL = "7".repeat(64);
    const draftKeys = [dmDraftKey(`${ACCOUNT}:${PEER}`), queue.scopedDraftKey(GROUP, CHANNEL),
      dmDraftKey(`${ACCOUNT}:${OTHER}`), queue.scopedDraftKey(OTHER_GROUP, CHANNEL)];
    const replyKeys = [`${ACCOUNT}:${PEER}`, queue.scopedSendKey(GROUP, CHANNEL),
      `${ACCOUNT}:${OTHER}`, queue.scopedSendKey(OTHER_GROUP, CHANNEL)];
    for (const key of draftKeys) conversationDrafts.type(key, "MARKER");
    for (const key of replyKeys) {
      composerReplies.attach(key);
      composerReplies.begin(key, { targetId: "m", authorAccountId: PEER, authorName: "Aiko", own: false, excerpt: "MARKER", hasAttachments: false });
    }
    const files = (name: string) => ({ selectionToken: name, generation: 0, expiresAtMs: "1", files: [{ fileName: `${name}.pdf`, sizeBytes: "5" }] });
    const locked = { accountId: ACCOUNT, peerAccountId: PEER }, open = { accountId: ACCOUNT, peerAccountId: OTHER };
    dmTray.adoptExternal(locked, files("locked"));
    dmTray.adoptExternal(open, files("open"));
    let answer!: (picked: ReturnType<typeof files>) => void;
    vi.mocked(bridge.pickDmAttachments).mockReturnValue(new Promise((resolve) => { answer = resolve; }));
    const picking = dmTray.pick(locked);

    purgeChatLockTraces(ACCOUNT, new Set<ChatKey>([KEY, `group:${GROUP}`]));
    answer(files("late"));
    await picking;

    expect(draftKeys.map((key) => conversationDrafts.read(key).text)).toEqual(["", "", "MARKER", "MARKER"]);
    expect(Object.keys(composerReplies.store.getState().replies)).toEqual(replyKeys.slice(2));
    expect(Object.keys(dmTray.store.getState().trays)).toEqual([dmTrayKey(open)]);
    const freed = vi.mocked(bridge.discardDmAttachmentSelection).mock.calls;
    expect(new Set(freed.map(([peer, token]) => `${peer}/${token}`))).toEqual(new Set([`${PEER}/locked`, `${PEER}/late`]));
  });

  it("leaves messages already on their way in the send queues", async () => {
    const { purgeChatLockTraces } = await load();
    const { scopedSendQueue } = await import("../scopedSpaces/scopedSendQueue");
    const GROUP = "9".repeat(64);
    scopedSendQueue.enqueue({ spaceId: GROUP, channelId: "7".repeat(64) }, "already sent");
    purgeChatLockTraces(ACCOUNT, new Set<ChatKey>([`group:${GROUP}`]));
    expect(Object.values(scopedSendQueue.store.getState().rows).flat().map((row) => row.text)).toEqual(["already sent"]);
  });

  it("drops a locked group's message window, not a Space's, and closes the question on screen", async () => {
    const { purgeChatLockTraces } = await load();
    const [{ scopedSpaceQueryStore }, { requestConfirm, confirmQueue }] = await Promise.all([
      import("../scopedSpaces/scopedSpaceQueryStore"),
      import("../../shared/ui/overlay/useConfirm"),
    ]);
    const GROUP = "9".repeat(64), SPACE = "8".repeat(64);
    scopedSpaceQueryStore.getState().activateAccount(ACCOUNT);
    for (const spaceId of [GROUP, SPACE]) {
      scopedSpaceQueryStore.getState().replace(`messages:${spaceId}:c`, { kind: "messages", spaceId, channelId: "c",
        status: "ready", messages: [], nextCursor: null, requestGeneration: 1, errorCode: null });
    }
    const asked = requestConfirm({ title: "Remove Aiko?", description: "Secret group", confirmLabel: "Remove" });
    purgeChatLockTraces(ACCOUNT, new Set<ChatKey>([`group:${GROUP}`]));
    expect(Object.keys(scopedSpaceQueryStore.getState().entries)).toEqual([`messages:${SPACE}:c`]);
    expect(confirmQueue.head()).toBeNull();
    await expect(asked).resolves.toEqual({ status: "cancelled" });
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
