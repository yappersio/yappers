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
import { ME, SPACE, channelSummary } from "./notificationFixtures";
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
function channels(unread: number) {
  scopedSpaceQueryStore.getState().replace(scopedChannelsKey(SPACE), {
    kind: "channels",
    spaceId: SPACE,
    status: "ready",
    requestGeneration: unread,
    categories: [],
    errorCode: null,
    channels: Array.from({ length: 10 }, (_, i) =>
      channelSummary({ channelId: i.toString(16).padStart(64, "0"), unreadCount: unread }),
    ),
  });
}
it("real source owner fetches ten pages/markers once, despite list refetches and live bursts", async () => {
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
