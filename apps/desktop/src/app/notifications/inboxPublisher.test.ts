import { afterEach, beforeEach, expect, it, vi } from "vitest";
vi.mock("./deviceInboxDatabase", () => ({
  readDeviceInbox: async () => undefined,
  writeDeviceInbox: async () => {},
}));
import {
  activateInbox,
  acknowledgeInbox,
  flushInboxWrites,
  inboxStore,
  resolveInbox,
} from "./inboxStore";
import { installInboxDelivery, publishInboxEvent } from "./inboxPublisher";
import { DEFAULT_INBOX_PREFERENCES } from "./inboxRegistry";
import { inboxPreferencesStore } from "./inboxPreferences";
import {
  DEFAULT_NOTIFICATION_PREFERENCES,
  notificationPreferencesStore,
} from "./notificationPreferences";
import type { InboxEvent } from "./inboxModel";
const sink = vi.fn();
let uninstall = () => {};
const event = (id: string): InboxEvent => ({
  id,
  kind: "mention",
  at: Date.now(),
  actor: "Aiko",
  context: "general",
  source: {
    type: "channel",
    space: "tokyo",
    channel: "general",
    message: id,
    createdAt: Date.now(),
  },
  ext: {},
});
beforeEach(async () => {
  vi.useFakeTimers();
  sink.mockReset();
  inboxPreferencesStore.setState({ preferences: DEFAULT_INBOX_PREFERENCES });
  notificationPreferencesStore.setState({ preferences: DEFAULT_NOTIFICATION_PREFERENCES });
  await activateInbox("one");
  uninstall = installInboxDelivery(sink);
});
afterEach(async () => {
  uninstall();
  await flushInboxWrites();
  await activateInbox(null);
  vi.useRealTimers();
});
it("a burst changes the inbox immediately and produces one aggregated delivery", async () => {
  publishInboxEvent("one", event("m1"));
  publishInboxEvent("one", event("m2"));
  publishInboxEvent("one", event("m3"));
  await vi.advanceTimersByTimeAsync(0);
  expect(inboxStore.getState().document.items).toHaveLength(1);
  expect(inboxStore.getState().document.items[0].count).toBe(3);
  expect(sink).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(400);
  expect(sink).toHaveBeenCalledTimes(1);
  expect(sink.mock.calls[0][0].count).toBe(3);
});
it("read or source-resolved news is withdrawn before its queued OS delivery", async () => {
  publishInboxEvent("one", event("read"));
  await vi.advanceTimersByTimeAsync(0);
  acknowledgeInbox("read");
  await vi.advanceTimersByTimeAsync(400);
  expect(sink).not.toHaveBeenCalled();
  publishInboxEvent("one", {
    ...event("resolved"),
    source: {
      type: "channel",
      space: "other",
      channel: "general",
      message: "resolved",
      createdAt: 1,
    },
  });
  await vi.advanceTimersByTimeAsync(0);
  resolveInbox({ channelCursors: { "other/general": "0000000000000001resolved" } });
  await vi.advanceTimersByTimeAsync(400);
  expect(sink).not.toHaveBeenCalled();
});
it("muted conversations emit nothing and DND retains quiet history", async () => {
  notificationPreferencesStore.setState({
    preferences: { ...DEFAULT_NOTIFICATION_PREFERENCES, mutedSpaces: ["tokyo"] },
  });
  publishInboxEvent("one", event("muted"));
  await vi.advanceTimersByTimeAsync(500);
  expect(inboxStore.getState().document.items).toHaveLength(0);
  notificationPreferencesStore.setState({
    preferences: { ...DEFAULT_NOTIFICATION_PREFERENCES, doNotDisturb: true },
  });
  publishInboxEvent("one", event("quiet"));
  await vi.advanceTimersByTimeAsync(500);
  expect(inboxStore.getState().document.items).toHaveLength(1);
  expect(sink).not.toHaveBeenCalled();
});
it("disabled friend notifications still retain acknowledged recent requests", async () => {
  inboxPreferencesStore.setState({
    preferences: {
      ...DEFAULT_INBOX_PREFERENCES,
      categories: { ...DEFAULT_INBOX_PREFERENCES.categories, friends: false },
    },
  });
  publishInboxEvent("one", {
    ...event("friend"),
    kind: "friendRequest",
    source: { type: "friend", peer: "aiko", requestId: "r1" },
  });
  await vi.advanceTimersByTimeAsync(500);
  expect(inboxStore.getState().document.items[0].acknowledgedAt).not.toBeNull();
  expect(sink).not.toHaveBeenCalled();
});
it("account changes cancel queued attention and reject old-account producers", async () => {
  publishInboxEvent("one", event("old"));
  await vi.advanceTimersByTimeAsync(0);
  await activateInbox("two");
  publishInboxEvent("one", event("stale"));
  await vi.advanceTimersByTimeAsync(500);
  expect(inboxStore.getState().document.items).toHaveLength(0);
  expect(sink).not.toHaveBeenCalled();
});
it("clock-skewed mentions retain OS delivery and local receipt time", async () => {
  publishInboxEvent("one", { ...event("future"), at: Date.now() + 120_000 });
  await vi.advanceTimersByTimeAsync(400);
  expect(inboxStore.getState().document.items[0].at).toBeLessThanOrEqual(Date.now());
  expect(sink).toHaveBeenCalledTimes(1);
});
it("ordinary messages are OS-only and disabled non-Friends kinds are dropped", async () => {
  for (const kind of ["directMessage", "channelMessage"] as const) {
    publishInboxEvent("one", { ...event(kind), kind }, { toast: true, sound: "message" });
  }
  publishInboxEvent("one", { ...event("reaction"), kind: "reaction" });
  publishInboxEvent("one", { ...event("voice"), kind: "voiceActivity" });
  await vi.advanceTimersByTimeAsync(500);
  expect(inboxStore.getState().document.items).toEqual([]);
  expect(sink).toHaveBeenCalledTimes(2);
});

it("promotes a quiet unread backfill once when its live event arrives", async () => {
  const historical = { ...event("late-live"), backfilled: true as const };
  publishInboxEvent("one", historical, { toast: false, sound: null });
  await vi.advanceTimersByTimeAsync(500);
  expect(sink).not.toHaveBeenCalled();
  publishInboxEvent(
    "one",
    { ...historical, backfilled: undefined },
    { toast: true, sound: "mention" },
  );
  publishInboxEvent(
    "one",
    { ...historical, backfilled: undefined },
    { toast: true, sound: "mention" },
  );
  await vi.advanceTimersByTimeAsync(500);
  expect(sink).toHaveBeenCalledTimes(1);
  expect(inboxStore.getState().document.items).toHaveLength(1);
  expect(inboxStore.getState().document.items[0].count).toBe(1);
});
it("never promotes acknowledged or resolved backfilled rows", async () => {
  publishInboxEvent(
    "one",
    { ...event("seen-history"), backfilled: true },
    { toast: false, sound: null },
  );
  await vi.advanceTimersByTimeAsync(0);
  acknowledgeInbox("seen-history");
  publishInboxEvent("one", event("seen-history"), { toast: true, sound: "mention" });
  await vi.advanceTimersByTimeAsync(500);
  expect(sink).not.toHaveBeenCalled();
});
it("keeps explicit no-delivery decisions quiet while retaining the bell row", async () => {
  publishInboxEvent("one", event("watching"), null);
  await vi.advanceTimersByTimeAsync(500);
  expect(inboxStore.getState().document.items).toHaveLength(1);
  expect(sink).not.toHaveBeenCalled();
});

it("failed-session deduplication resets at a new inbox lifetime", async () => {
  inboxStore.setState({ readFailed: true });
  publishInboxEvent("one", event("failed-duplicate"));
  publishInboxEvent("one", event("failed-duplicate"));
  await vi.advanceTimersByTimeAsync(0);
  expect(sink).toHaveBeenCalledTimes(1);
  await activateInbox("one");
  inboxStore.setState({ readFailed: true });
  publishInboxEvent("one", event("failed-duplicate"));
  await vi.advanceTimersByTimeAsync(0);
  expect(sink).toHaveBeenCalledTimes(2);
  expect(inboxStore.getState().document.items).toEqual([]);
});
