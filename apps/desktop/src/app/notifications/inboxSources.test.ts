import { notificationLevelsStore } from "./notificationLevels";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AppInvalidatedEvent } from "../../bridge/stateEvents";
const io = vi.hoisted(() => ({
  marker: vi.fn(),
  pages: vi.fn(),
  read: vi.fn(),
  write: vi.fn(),
  listeners: new Set<(event: AppInvalidatedEvent) => void>(),
}));
vi.mock("./deviceInboxDatabase", () => ({
  readDeviceInbox: io.read,
  writeDeviceInbox: io.write,
  clearDeviceInbox: vi.fn(),
}));
vi.mock("../../bridge/stateEvents", async (original) => ({
  ...(await original<typeof import("../../bridge/stateEvents")>()),
  listenForInvalidations: async (listener: (event: AppInvalidatedEvent) => void) => {
    io.listeners.add(listener);
    return () => {
      io.listeners.delete(listener);
    };
  },
}));
vi.mock("../../bridge/scopedMessagesBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/scopedMessagesBridge")>()),
  scopedChannelReadMarker: io.marker,
  scopedChannelMessages: io.pages,
}));
vi.mock("../../features/backup/backupBuddyStore", async (original) => ({
  ...(await original<typeof import("../../features/backup/backupBuddyStore")>()),
  refreshBackupBuddies: vi.fn().mockResolvedValue(undefined),
}));
import { startInboxSources } from "./inboxSources";
import { createInboxSpaceSources } from "./inboxSpaceSources";
import { createHarness } from "./notificationHarness";
import {
  ME,
  SPACE,
  GENERAL,
  BOB,
  channelSummary,
  scopedMessage,
  contact,
  spaceSummary,
} from "./notificationFixtures";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import {
  scopedChannelsKey,
  SCOPED_SPACE_LIST_KEY,
} from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { activateInbox, addInboxEvent, inboxStore } from "./inboxStore";
import { channelMessageCursor, inboxUnread } from "./inboxModel";
import { installInboxDelivery } from "./inboxPublisher";
import { beginChannelLook } from "./channelLookActivity";
import { backupBuddyStore } from "../../features/backup/backupBuddyStore";
import type { AccountBackupStatus } from "../../features/settings/accountStateExport";
let stop = () => {};
beforeEach(async () => {
  vi.useFakeTimers();
  vi.stubGlobal("window", {
    setInterval,
    clearInterval,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  });
  notificationLevelsStore.setState({ levels: {}, totals: {} });
  backupBuddyStore.setState({ accountId: null, status: null, flow: null });
  io.read.mockResolvedValue(undefined);
  io.marker.mockResolvedValue(null);
  io.pages.mockResolvedValue({ messages: [] });
  const harness = createHarness();
  const load = harness.canonical.getState().loadState;
  if (load.kind !== "ready") throw new Error("missing fixture");
  canonicalStore.getState().acceptSnapshot(load.snapshot);
  scopedSpaceQueryStore.getState().reset();
  scopedSpaceQueryStore.getState().activateAccount(ME);
  await activateInbox(ME);
});
afterEach(async () => {
  stop();
  backupBuddyStore.setState({ accountId: null, status: null, flow: null });
  io.listeners.clear();
  await activateInbox(null);
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

it.each([true, false])(
  "only quiets the first valid buddy snapshot (already picked: %s)",
  async (alreadyPicked) => {
    const status: AccountBackupStatus = {
      enabled: true,
      importPending: false,
      ownBackup: null,
      waitingForUnlock: false,
      heldForOthers: 0,
      heldBytes: 0,
      unverified: false,
     
      buddies: [],
    };
    const picked = {
      accountId: BOB,
      trustsBack: true,
      trusted: false,
      verifiedAtMs: null,
      holdingBytes: null,
    };
    const sink = vi.fn(),
      uninstall = installInboxDelivery(sink);
    backupBuddyStore.setState({ accountId: ME, status: null });
    stop = startInboxSources(ME);
    try {
      await vi.advanceTimersByTimeAsync(500); // A missing status is not a baseline.
      backupBuddyStore.setState({ status: { ...status, buddies: alreadyPicked ? [picked] : [] } });
      await vi.advanceTimersByTimeAsync(1000);
      backupBuddyStore.setState({ status: { ...status, buddies: [picked] } });
      await vi.advanceTimersByTimeAsync(1000);
      expect(
        inboxStore.getState().document.items.filter((row) => row.kind === "buddyPicked"),
      ).toHaveLength(1);
      expect(sink.mock.calls.filter((call) => call[0].kind === "buddyPicked")).toHaveLength(
        alreadyPicked ? 0 : 1,
      );
    } finally {
      uninstall();
    }
  },
);

function invalidate(
  scopes: AppInvalidatedEvent["scopes"],
  full = false,
  accountId = ME,
  fullCause: AppInvalidatedEvent["fullCause"] = full ? "lag" : null,
) {
  for (const listener of io.listeners)
    listener({
      revision: 2,
      accountId,
      sessionId: 1,
      full,
      fullCause,
      scopes,
    });
}
async function pendingMention(channel = GENERAL) {
  const event = {
    id: `pending:${channel}`,
    kind: "mention" as const,
    at: Date.now(),
    actor: "Bob",
    context: "general",
    source: {
      type: "channel" as const,
      space: SPACE,
      channel,
      message: "d".repeat(64),
      createdAt: Date.now() - 1000,
    },
    ext: {},
  };
  await addInboxEvent(ME, event);
  return event;
}
it.each([
  {
    name: "a local manual read's Space-list invalidation",
    scopes: [{ kind: "spaceList" }] as AppInvalidatedEvent["scopes"],
    full: false,
  },
  { name: "a lagged full invalidation", scopes: [], full: true },
])(
  "resolves a pending mention live after $name without a changed channel count",
  async ({ scopes, full }) => {
    scopedSpaceQueryStore.getState().replace(scopedChannelsKey(SPACE), {
      kind: "channels",
      spaceId: SPACE,
      status: "ready",
      requestGeneration: 1,
      categories: [],
      errorCode: null,
      channels: [channelSummary({ channelId: GENERAL, unreadCount: 0 })],
    });
    const event = await pendingMention();
    stop = startInboxSources(ME);
    await vi.advanceTimersByTimeAsync(500);
    expect(
      inboxStore.getState().document.items.find((row) => row.id === event.id)?.outcome,
    ).toBeNull();
    // A scope is only a reason to re-read authority, never evidence that a
    // sibling or this device read the row. An unchanged local marker keeps it pending.
    invalidate(scopes, full);
    await vi.advanceTimersByTimeAsync(500);
    expect(
      inboxStore.getState().document.items.find((row) => row.id === event.id)?.outcome,
    ).toBeNull();
    io.marker.mockClear();
    io.marker.mockResolvedValue(channelMessageCursor({ ...event.source, createdAt: Date.now() }));
    for (let i = 0; i < 5; i++) invalidate(scopes, full);
    await vi.advanceTimersByTimeAsync(1000);
    const item = inboxStore.getState().document.items.find((row) => row.id === event.id)!;
    expect(item.outcome).toBe("read");
    expect(inboxUnread(item)).toBe(false);
    expect(io.marker).toHaveBeenCalledExactlyOnceWith(SPACE, GENERAL);
    expect(io.pages).not.toHaveBeenCalled();
  },
);
it("drains only unresolved markers in bounded passes without loaded channel lists", async () => {
  for (let i = 0; i < 15; i++) await pendingMention(i.toString(16).padStart(64, "0"));
  stop = startInboxSources(ME);
  await vi.advanceTimersByTimeAsync(300);
  invalidate([{ kind: "spaceList" }], false, BOB);
  await vi.advanceTimersByTimeAsync(300);
  expect(io.marker).not.toHaveBeenCalled();
  io.marker.mockResolvedValue("f".repeat(80));
  for (let i = 0; i < 5; i++) invalidate([{ kind: "spaceList" }]);
  await vi.advanceTimersByTimeAsync(250);
  expect(io.marker).toHaveBeenCalledTimes(10);
  await vi.advanceTimersByTimeAsync(1000);
  expect(io.marker).toHaveBeenCalledTimes(15);
  expect(inboxStore.getState().document.items.every((row) => row.outcome === "read")).toBe(true);
  invalidate([{ kind: "spaceList" }]);
  await vi.advanceTimersByTimeAsync(500);
  expect(io.marker).toHaveBeenCalledTimes(15);
  expect(io.pages).not.toHaveBeenCalled();
});
it("does not lose an invalidation while an older marker read is still in flight", async () => {
  const event = await pendingMention();
  let finish!: (cursor: string | null) => void;
  io.marker.mockReturnValueOnce(
    new Promise<string | null>((resolve) => {
      finish = resolve;
    }),
  );
  stop = startInboxSources(ME);
  await vi.advanceTimersByTimeAsync(300);
  invalidate([{ kind: "spaceList" }]);
  await vi.advanceTimersByTimeAsync(300);
  expect(io.marker).toHaveBeenCalledTimes(1);
  io.marker.mockResolvedValue(channelMessageCursor(event.source));
  invalidate([{ kind: "spaceList" }]);
  await vi.advanceTimersByTimeAsync(300);
  finish(null);
  await vi.advanceTimersByTimeAsync(1000);
  expect(io.marker).toHaveBeenCalledTimes(2);
  expect(inboxStore.getState().document.items.find((row) => row.id === event.id)?.outcome).toBe(
    "read",
  );
  expect(io.pages).not.toHaveBeenCalled();
});
it("channel-only invalidations add no marker or page reads despite a pending mention", async () => {
  notificationLevelsStore.setState({ levels: { [SPACE]: "mentions" } });
  scopedSpaceQueryStore.getState().replace(scopedChannelsKey(SPACE), {
    kind: "channels",
    spaceId: SPACE,
    status: "ready",
    requestGeneration: 1,
    categories: [],
    errorCode: null,
    channels: [channelSummary({ channelId: GENERAL, unreadCount: 0 })],
  });
  const event = await pendingMention();
  stop = startInboxSources(ME);
  await vi.advanceTimersByTimeAsync(500);
  io.marker.mockClear();
  for (let i = 0; i < 20; i++) {
    invalidate([{ kind: "spaceChannel", spaceId: SPACE, channelId: GENERAL }]);
    await vi.advanceTimersByTimeAsync(300);
  }
  expect(io.marker).not.toHaveBeenCalled();
  expect(io.pages).not.toHaveBeenCalled();
  expect(
    inboxStore.getState().document.items.find((row) => row.id === event.id)?.outcome,
  ).toBeNull();
});
it("ignores unrelated command-wide invalidations but honors a Space-list scope", async () => {
  const event = await pendingMention();
  stop = startInboxSources(ME);
  await vi.advanceTimersByTimeAsync(300);
  for (let i = 0; i < 10; i++) {
    invalidate([], true, ME, "command");
    await vi.advanceTimersByTimeAsync(300);
  }
  expect(io.marker).not.toHaveBeenCalled();
  expect(io.pages).not.toHaveBeenCalled();
  io.marker.mockResolvedValue(channelMessageCursor(event.source));
  invalidate([{ kind: "spaceList" }], true, ME, "command");
  await vi.advanceTimersByTimeAsync(500);
  expect(io.marker).toHaveBeenCalledExactlyOnceWith(SPACE, GENERAL);
  expect(inboxStore.getState().document.items.find((row) => row.id === event.id)?.outcome).toBe(
    "read",
  );
});
it.each(["left", "archived", "absent"] as const)(
  "skips marker and page reads for a %s Space",
  async (kind) => {
    const event = await pendingMention();
    scopedSpaceQueryStore.getState().replace(SCOPED_SPACE_LIST_KEY, {
      kind: "spaceList",
      status: "ready",
      requestGeneration: 1,
      errorCode: null,
      syncing: [],
      spaces:
        kind === "absent"
          ? []
          : [spaceSummary({ isMember: kind !== "left", archived: kind === "archived" })],
    });
    scopedSpaceQueryStore.getState().replace(scopedChannelsKey(SPACE), {
      kind: "channels",
      spaceId: SPACE,
      status: "ready",
      requestGeneration: 1,
      categories: [],
      errorCode: null,
      channels: [channelSummary({ channelId: GENERAL, unreadCount: 1 })],
    });
    stop = startInboxSources(ME);
    await vi.advanceTimersByTimeAsync(500);
    invalidate([{ kind: "spaceList" }]);
    await vi.advanceTimersByTimeAsync(1000);
    expect(io.marker).not.toHaveBeenCalled();
    expect(io.pages).not.toHaveBeenCalled();
    expect(
      inboxStore.getState().document.items.find((row) => row.id === event.id)?.outcome,
    ).toBeNull();
  },
);
function channels(unread: number, count = 10) {
  scopedSpaceQueryStore.getState().replace(scopedChannelsKey(SPACE), {
    kind: "channels",
    spaceId: SPACE,
    status: "ready",
    requestGeneration: unread,
    categories: [],
    errorCode: null,
    channels: Array.from({ length: count }, (_, i) =>
      channelSummary({ channelId: i.toString(16).padStart(64, "0"), unreadCount: unread }),
    ),
  });
}
it("source owner avoids repeated reads after list refreshes and live bursts", async () => {
  channels(1);
  stop = startInboxSources(ME);
  await vi.advanceTimersByTimeAsync(3000);
  expect(io.pages).toHaveBeenCalledTimes(10);
  expect(io.marker).toHaveBeenCalledTimes(10);
  for (let i = 0; i < 3; i++) {
    channels(1);
    await vi.advanceTimersByTimeAsync(300);
  }
  expect(io.pages).toHaveBeenCalledTimes(10);
  expect(io.marker).toHaveBeenCalledTimes(10);
  for (let i = 0; i < 10; i++)
    beginChannelLook(ME, `${SPACE}/${i.toString(16).padStart(64, "0")}`)(true);
  channels(2);
  await vi.advanceTimersByTimeAsync(500);
  expect(io.pages).toHaveBeenCalledTimes(10);
  expect(io.marker).toHaveBeenCalledTimes(10);
});
it("non-message source events still reach OS when the inbox is unreadable", async () => {
  io.read.mockRejectedValueOnce(new Error("blocked"));
  await activateInbox(ME);
  const sink = vi.fn(),
    uninstall = installInboxDelivery(sink);
  stop = startInboxSources(ME);
  await vi.advanceTimersByTimeAsync(300);
  const load = canonicalStore.getState().loadState;
  if (load.kind !== "ready" || load.snapshot.account.state !== "ready")
    throw new Error("missing fixture");
  canonicalStore.getState().acceptSnapshot({
    ...load.snapshot,
    revision: load.snapshot.revision + 1,
    account: {
      ...load.snapshot.account,
      devices: {
        manifestId: "new",
        items: [
          {
            deviceId: "phone",
            deviceGeneration: 1,
            isLocal: false,
            status: "active",
            name: "Phone",
            platform: null,
            irohEndpointId: null,
            addedAtMs: null,
            lastActiveAtMs: null, unused: false, unseenSinceRestore: false, inactive: false,
          },
        ],
      },
    },
  });
  await vi.advanceTimersByTimeAsync(500);
  expect(sink.mock.calls.some((call) => call[0].kind === "deviceAdded")).toBe(true);
  expect(inboxStore.getState().document.items).toEqual([]);
  expect(io.write).not.toHaveBeenCalled();
  uninstall();
});

it("mentions-level looks read no page without the backend's mention flag", async () => {
  notificationLevelsStore.setState({ levels: { [SPACE]: "mentions" } });
  const harness = createHarness();
  harness.deps.emit = vi.fn();
  await harness.start();
  const setList = (unread: number) =>
    scopedSpaceQueryStore.getState().replace(scopedChannelsKey(SPACE), {
      kind: "channels",
      spaceId: SPACE,
      status: "ready",
      requestGeneration: unread,
      categories: [],
      errorCode: null,
      channels: [channelSummary({ channelId: GENERAL, unreadCount: unread })],
    });
  setList(0);
  stop = startInboxSources(ME);
  await vi.advanceTimersByTimeAsync(300);
  try {
    for (let i = 1; i <= 20; i++) {
      harness.world.pages.set(`${SPACE}/${GENERAL}`, [
        scopedMessage({ text: "ordinary", createdAtMs: Date.now() }),
      ]);
      await harness.emit([{ kind: "spaceChannel", spaceId: SPACE, channelId: GENERAL }]);
      setList(i);
      await vi.advanceTimersByTimeAsync(300);
    }
    expect(harness.fetchChannelMessages).not.toHaveBeenCalled();
    expect(harness.deps.emit).not.toHaveBeenCalled();
  } finally {
    harness.engine.stop();
  }
});

it("mentions-level looks read the page when the backend flags a mention", async () => {
  notificationLevelsStore.setState({ levels: { [SPACE]: "mentions" } });
  const harness = createHarness();
  await harness.start();
  try {
    harness.world.pages.set(`${SPACE}/${GENERAL}`, [
      scopedMessage({ roleMention: true, text: "for you", createdAtMs: Date.now() }),
    ]);
    await harness.emit([
      { kind: "spaceChannel", spaceId: SPACE, channelId: GENERAL, mentionsReader: true },
    ]);
    expect(harness.fetchChannelMessages).toHaveBeenCalledExactlyOnceWith(SPACE, GENERAL);
    expect(harness.notifier.show).toHaveBeenCalled();
    expect(harness.notifier.show.mock.calls[0]?.[0]).toMatchObject({
      body: "Alice mentioned you: for you",
    });
  } finally {
    harness.engine.stop();
  }
});
it("reads the page for a mention that shares its look with a plain message", async () => {
  notificationLevelsStore.setState({ levels: { [SPACE]: "mentions" } });
  const harness = createHarness();
  await harness.start();
  try {
    harness.world.pages.set(`${SPACE}/${GENERAL}`, [
      scopedMessage({ roleMention: true, text: "for you", createdAtMs: Date.now() }),
    ]);
    await harness.emit([
      { kind: "spaceChannel", spaceId: SPACE, channelId: GENERAL },
      { kind: "spaceChannel", spaceId: SPACE, channelId: GENERAL, mentionsReader: true },
    ]);
    await harness.settle();
    expect(harness.notifier.show).toHaveBeenCalledOnce();
  } finally {
    harness.engine.stop();
  }
});
it("broken storage deduplicates repeated contact and join snapshots in memory", async () => {
  io.read.mockRejectedValueOnce(new Error("blocked"));
  await activateInbox(ME);
  const sink = vi.fn(),
    uninstall = installInboxDelivery(sink);
  stop = startInboxSources(ME);
  await vi.advanceTimersByTimeAsync(300);
  const load = canonicalStore.getState().loadState;
  if (load.kind !== "ready" || load.snapshot.account.state !== "ready") throw new Error("fixture");
  const requestedAt = Date.now();
  const { scopedJoinRequestsKey } =
    await import("../../features/scopedSpaces/scopedSpaceQueryRuntime");
  try {
    for (let i = 0; i < 4; i++) {
      canonicalStore.getState().acceptSnapshot({
        ...load.snapshot,
        revision: load.snapshot.revision + i + 1,
        account: {
          ...load.snapshot.account,
          contacts: [
            contact({ accountId: BOB, state: "pending", canAccept: true, requestId: "request" }),
          ],
        },
      });
      scopedSpaceQueryStore.getState().replace(scopedJoinRequestsKey(SPACE), {
        kind: "joinRequests",
        spaceId: SPACE,
        status: "ready",
        requestGeneration: i,
        errorCode: null,
        refusedCount: 0,
        lastRefusedAtMs: null,
        requests: [
          {
            requesterAccountId: BOB,
            requestedAtMs: requestedAt,
            displayName: "Bob",
            linkOperationId: null,
            note: null,
          },
        ],
      });
      await vi.advanceTimersByTimeAsync(300);
    }
    expect(sink.mock.calls.filter((call) => call[0].kind === "friendRequest")).toHaveLength(1);
    expect(sink.mock.calls.filter((call) => call[0].kind === "joinRequest")).toHaveLength(1);
    expect(io.write).not.toHaveBeenCalled();
  } finally {
    uninstall();
  }
});

it("the real owner drains deferred unread channels on a subsequent bounded pass", async () => {
  channels(1, 15);
  stop = startInboxSources(ME);
  await vi.advanceTimersByTimeAsync(3000);
  expect(io.pages).toHaveBeenCalledTimes(15);
  expect(io.marker).toHaveBeenCalledTimes(15);
});
it("a stale row in channel eleven gets its marker even with no unread messages", async () => {
  const { addInboxEvent } = await import("./inboxStore");
  const channel = (10).toString(16).padStart(64, "0");
  await addInboxEvent(ME, {
    id: "stale-eleven",
    kind: "mention",
    at: Date.now(),
    actor: "Aiko",
    context: "general",
    source: {
      type: "channel",
      space: SPACE,
      channel,
      message: "a".repeat(64),
      createdAt: Date.now() - 1000,
    },
    ext: {},
  });
  io.marker.mockResolvedValue("f".repeat(80));
  channels(0, 15);
  stop = startInboxSources(ME);
  await vi.advanceTimersByTimeAsync(500);
  expect(io.marker).toHaveBeenCalledExactlyOnceWith(SPACE, channel);
  expect(io.pages).not.toHaveBeenCalled();
  expect(
    inboxStore.getState().document.items.find((row) => row.id === "stale-eleven")?.outcome,
  ).toBe("read");
});

it("message-only query changes do not rebuild relationship names", async () => {
  const people = await import("../../features/people/personName");
  const { createInboxRelationshipSources } = await import("./inboxRelationshipSources");
  const build = vi.spyOn(people, "memberNamesFromEntries");
  const load = canonicalStore.getState().loadState;
  if (load.kind !== "ready" || load.snapshot.account.state !== "ready") {
    throw new Error("missing fixture");
  }
  const snapshot = load.snapshot;
  const account = load.snapshot.account;
  const reader = createInboxRelationshipSources({
    accountId: ME, startedAt: Date.now(), active: () => true,
    changed: new WeakSet(), schedule: vi.fn(), emit: vi.fn(),
    allowed: () => true, spaceName: () => "Tokyo",
  }, {});
  try {
    for (let i = 0; i < 4; i++) reader.read(account, snapshot, Date.now());
    expect(build).toHaveBeenCalledTimes(1);
    const held = reader.contacts().names;
    reader.read(account, snapshot, Date.now());
    expect(reader.contacts().names).toBe(held);
    const entries = scopedSpaceQueryStore.getState().entries;
    scopedSpaceQueryStore.setState({ entries: { ...entries } });
    reader.read(account, snapshot, Date.now());
    expect(build).toHaveBeenCalledTimes(1);
    scopedSpaceQueryStore.getState().replace("messages:cache-test", {
      kind: "messages", spaceId: SPACE, channelId: GENERAL,
      messages: [scopedMessage()], nextCursor: null,
      status: "ready", requestGeneration: 1, errorCode: null,
    });
    reader.read(account, snapshot, Date.now());
    expect(build).toHaveBeenCalledTimes(1);
    expect(reader.contacts().names).toBe(held);
    scopedSpaceQueryStore.getState().replace("members:cache-test", {
      kind: "members", spaceId: SPACE, members: [],
      status: "ready", requestGeneration: 1, errorCode: null,
    });
    reader.read(account, snapshot, Date.now());
    expect(build).toHaveBeenCalledTimes(2);
    reader.read({ ...account, contacts: [...account.contacts] }, snapshot, Date.now());
    expect(build).toHaveBeenCalledTimes(3);
  } finally { build.mockRestore(); }
});

it.each(["evicted", "hidden", "account", "stopped"])(
  "a late marker does not restore a %s channel baseline",
  async (change) => {
    const event = await pendingMention();
    let finish!: (cursor: string | null) => void;
    io.marker.mockReturnValueOnce(new Promise<string | null>((resolve) => { finish = resolve; }));
    let alive = true;
    const source = createInboxSpaceSources({
      accountId: ME, startedAt: Date.now(), active: () => alive,
      changed: new WeakSet(), schedule: vi.fn(), emit: vi.fn(),
      allowed: () => false, spaceName: () => "Tokyo",
    }, () => ({ names: new Map(), friends: new Set() }), {}, vi.fn());
    const key = scopedChannelsKey(SPACE);
    scopedSpaceQueryStore.getState().replace(key, {
      kind: "channels", spaceId: SPACE, status: "ready", requestGeneration: 1,
      errorCode: null, categories: [], channels: [channelSummary({ channelId: GENERAL })],
    });
    const cursors = source.read(Date.now()).channelCursors;
    expect(io.marker).toHaveBeenCalledExactlyOnceWith(SPACE, GENERAL);
    if (change === "evicted") scopedSpaceQueryStore.getState().remove(key);
    if (change === "hidden") channels(0, 0);
    if (change === "account") scopedSpaceQueryStore.getState().activateAccount(BOB);
    if (change === "stopped") alive = false;
    finish("advanced");
    await vi.advanceTimersByTimeAsync(0);
    expect(cursors).toEqual({});
    // The same account's answer still resolves the row; a switched or stopped reader's does not.
    const row = inboxStore.getState().document.items.find((item) => item.id === event.id);
    expect(row?.outcome).toBe(change === "evicted" || change === "hidden" ? "read" : null);
    source.stop();
  },
);
