import { invoke } from "@tauri-apps/api/core";
import { beforeEach, expect, it, vi } from "vitest";
import { showSystemNotification } from "../../bridge/notificationBridge";
import { scopedMarkChannelRead } from "../../bridge/scopedMessagesBridge";
import { ConversationQueryAdapter } from "../../features/messages/ConversationQueryAdapter";
import { createConversationStore } from "../../features/messages/conversationStore";
import { markScopedChannelRead } from "../../features/scopedSpaces/scopedChannelMessagesQuery";
import { createScopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { createInboxDeliverySink } from "./inboxDeliverySink";
import type { InboxItem, InboxSource } from "./inboxModel";
import { createHarness } from "./notificationHarness";
import { createOsNotifier } from "./osNotifier";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../../bridge/scopedMessagesBridge", () => ({ scopedMarkChannelRead: vi.fn(), scopedChannelMessages: vi.fn() }));
beforeEach(() => { vi.mocked(invoke).mockReset().mockResolvedValue(undefined); vi.mocked(scopedMarkChannelRead).mockReset(); });

it.each([
  { type: "direct", peer: "peer", sequence: "7", createdAt: 1 },
  { type: "channel", space: "space", channel: "channel", message: "message", createdAt: 1 },
] satisfies InboxSource[])("keeps private history identity on a locked $type toast without a click target", async source => {
  const harness = createHarness();
  harness.world.focused = false;
  harness.world.locked = true;
  const target = source.type === "direct" ? { kind: "direct", peerAccountId: source.peer } :
    { kind: "channel", spaceId: source.space, channelId: source.channel };
  const item: InboxItem = { id: "notice", kind: "reply", at: 1, actor: "Private name", context: "Private text",
    source, ext: {}, count: 1, receipts: ["notice"], acknowledgedAt: null, outcome: null };
  const sink = createInboxDeliverySink({ accountId: "account", current: () => true,
    preferences: () => harness.preferences.getState().preferences, visualNotice: vi.fn(), locale: () => "en",
    environment: harness.deps.environment, sounds: harness.sounds, mobile: false,
    notifier: createOsNotifier(() => ({ noticeOne: "New message", noticeMany: "{count} new messages" }), { isPermissionGranted: async () => true, requestPermission: vi.fn(), sendNotification: showSystemNotification }) });
  sink(item, { toast: true, sound: null });
  for (let i = 0; i < 8; i++) await Promise.resolve();
  const copy = harness.deps.environment.copy();
  expect(invoke).toHaveBeenCalledExactlyOnceWith("show_system_notification", {
    title: copy.lockedTitle, body: copy.lockedBody, target: null,
    history: { accountId: "account", target },
    copy: { noticeOne: "New message", noticeMany: "{count} new messages", appLocked: "You have new activity. Unlock Yappers to see it." },
  });
});

it("clears DM history only after a confirmed advancing read", async () => {
  const store = createConversationStore();
  store.getState().activateAccount("account");
  let complete!: (value: { revision: number; readThroughSeq: string }) => void;
  const markRead = vi.fn(() => new Promise<{ revision: number; readThroughSeq: string }>(resolve => { complete = resolve; }));
  const adapter = new ConversationQueryAdapter(store, { getPage: vi.fn(), markRead });
  const pending = adapter.markVisibleRead("account", "peer", "9");
  expect(invoke).not.toHaveBeenCalled();
  complete({ revision: 1, readThroughSeq: "9" });
  expect(await pending).toBe(true);
  expect(invoke).toHaveBeenCalledExactlyOnceWith("clear_system_notifications", {
    history: { accountId: "account", target: { kind: "direct", peerAccountId: "peer" } },
  });
  const unchanged = adapter.markVisibleRead("account", "peer", "10");
  complete({ revision: 2, readThroughSeq: "9" });
  await unchanged;
  expect(invoke).toHaveBeenCalledTimes(1);
});

it.each(["failure", "account change"])("keeps DM history after a read %s", async outcome => {
  const store = createConversationStore();
  store.getState().activateAccount("account");
  let complete!: (value: { revision: number; readThroughSeq: string }) => void;
  let fail!: (reason: unknown) => void;
  const adapter = new ConversationQueryAdapter(store, { getPage: vi.fn(), markRead: () => new Promise((resolve, reject) => { complete = resolve; fail = reject; }) });
  const pending = adapter.markVisibleRead("account", "peer", "9");
  if (outcome === "failure") fail(new Error("read failed"));
  else { store.getState().activateAccount("other"); complete({ revision: 1, readThroughSeq: "9" }); }
  await pending;
  expect(invoke).not.toHaveBeenCalled();
});

it.each(["success", "failure", "account change"])("channel history cleanup follows confirmed read %s", async outcome => {
  const store = createScopedSpaceQueryStore();
  store.getState().activateAccount("account");
  let complete!: (value: { spaceId: string; channelId: string }) => void;
  let fail!: (reason: unknown) => void;
  vi.mocked(scopedMarkChannelRead).mockImplementation(() => new Promise((resolve, reject) => { complete = resolve; fail = reject; }));
  const pending = markScopedChannelRead(store, "space", "channel", "message");
  expect(invoke).not.toHaveBeenCalled();
  if (outcome === "failure") { fail(new Error("read failed")); await expect(pending).rejects.toThrow("read failed"); }
  else {
    if (outcome === "account change") store.getState().activateAccount("other");
    complete({ spaceId: "space", channelId: "channel" });
    await pending;
  }
  if (outcome === "success") expect(invoke).toHaveBeenCalledExactlyOnceWith("clear_system_notifications", {
    history: { accountId: "account", target: { kind: "channel", spaceId: "space", channelId: "channel" } },
  });
  else expect(invoke).not.toHaveBeenCalled();
});
