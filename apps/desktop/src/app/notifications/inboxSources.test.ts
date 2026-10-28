import { notificationLevelsStore } from "./notificationLevels";
import { channelLookState } from "./channelLookActivity";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
const io = vi.hoisted(() => ({ marker: vi.fn(), pages: vi.fn(), read: vi.fn(), write: vi.fn() }));
vi.mock("./deviceInboxDatabase", () => ({
  readDeviceInbox: io.read,
  writeDeviceInbox: io.write,
  clearDeviceInbox: vi.fn(),
}));
vi.mock("../../bridge/stateEvents", async (original) => ({
  ...(await original<typeof import("../../bridge/stateEvents")>()),
  listenForInvalidations: async () => () => {},
}));
vi.mock("../../bridge/scopedMessagesBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/scopedMessagesBridge")>()),
  scopedChannelReadMarker: io.marker,
  scopedChannelMessages: io.pages,
}));
import { startInboxSources } from "./inboxSources";
import { createHarness } from "./notificationHarness";
import {
  ME,
  SPACE,
  GENERAL,
  BOB,
  channelSummary,
  scopedMessage,
  contact,
} from "./notificationFixtures";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { scopedChannelsKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { activateInbox, inboxStore } from "./inboxStore";
import { installInboxDelivery } from "./inboxPublisher";
import { beginChannelLook } from "./channelLookActivity";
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
  io.read.mockResolvedValue(undefined);
  io.marker.mockResolvedValue(null);
  io.pages.mockResolvedValue({ messages: [] });
  const harness = createHarness();
  const load = harness.canonical.getState().loadState;
  if (load.kind !== "ready") throw new Error("missing fixture");
  canonicalStore.getState().acceptSnapshot(load.snapshot);
  scopedSpaceQueryStore.getState().activateAccount(ME);
  await activateInbox(ME);
});
afterEach(async () => {
  stop();
  await activateInbox(null);
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});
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
            lastActiveAtMs: null,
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

it("mentions-level looks avoid catch-up IPC even with no fresh rows", async () => {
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
      const before = channelLookState(ME, `${SPACE}/${GENERAL}`).version;
      harness.world.pages.set(`${SPACE}/${GENERAL}`, [
        scopedMessage({
          text: "ordinary",
          createdAtMs: Date.now(),
          ...(i % 2 === 0 ? { authorAccountId: ME } : {}),
        }),
      ]);
      await harness.emit([{ kind: "spaceChannel", spaceId: SPACE, channelId: GENERAL }]);
      expect(channelLookState(ME, `${SPACE}/${GENERAL}`).version).toBeGreaterThan(before);
      setList(i);
      await vi.advanceTimersByTimeAsync(300);
    }
    expect(io.marker).not.toHaveBeenCalled();
    expect(io.pages).not.toHaveBeenCalled();
    expect(harness.deps.emit).not.toHaveBeenCalled();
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
