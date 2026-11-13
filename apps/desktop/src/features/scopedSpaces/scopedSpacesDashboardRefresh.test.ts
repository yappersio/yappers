import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { scopedSpacesDashboard } from "../../bridge/scopedSpacesDashboardBridge";
import type { InvalidationScope } from "../../bridge/stateEvents";

import { loadScopedChannelMessages } from "./scopedChannelMessagesQuery";
import { applyScopedInvalidation } from "./scopedSpaceInvalidation";
import { scopedChannelMessagesKey, SCOPED_SPACES_DASHBOARD_KEY } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore, type ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { leaseScopedSpacesDashboard } from "./scopedSpacesDashboardQuery";

vi.mock("../../bridge/scopedSpacesDashboardBridge", () => ({ scopedSpacesDashboard: vi.fn() }));
vi.mock("./scopedSpaceQueries", () => ({
  fetchScopedSpaceList: vi.fn(),
  fetchScopedSpaceChannels: vi.fn(),
  fetchScopedSpaceMembers: vi.fn(),
  fetchScopedJoinRequests: vi.fn(),
  fetchScopedSpaceModeration: vi.fn(),
  fetchScopedSpaceRoles: vi.fn(),
  fetchScopedChannelAccess: vi.fn(),
}));
vi.mock("./scopedChannelMessagesQuery", () => ({ loadScopedChannelMessages: vi.fn() }));
vi.mock("./scopedVoiceParticipantsQuery", () => ({ fetchScopedVoiceParticipants: vi.fn() }));
vi.mock("../screenShare/streamersStore", () => ({
  streamers: { refreshCached: vi.fn(), refreshAllCached: vi.fn() },
}));

const ACCOUNT_ID = "c".repeat(64);
const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
/** The backend calls in the order they were made: the dashboard's, and the reader's channel page. */
let calls: string[] = [];

/** A store that once showed the dashboard and the reader's channel, so both entries are cached. */
function cachedStore(): ScopedSpaceQueryStore {
  const store = createScopedSpaceQueryStore();
  store.getState().activateAccount(ACCOUNT_ID);
  store.getState().replace(SCOPED_SPACES_DASHBOARD_KEY, { kind: "spacesDashboard", status: "ready",
    spaces: [], requestGeneration: 1, errorCode: null });
  store.getState().replace(scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID), { kind: "messages",
    spaceId: SPACE_ID, channelId: CHANNEL_ID, status: "ready", messages: [], nextCursor: null,
    requestGeneration: 1, errorCode: null });
  store.getState().retain(ACCOUNT_ID, scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID));
  return store;
}

/** A busy moment: messages in the reader's channel and presence changes, one event each. */
function burst(store: ScopedSpaceQueryStore): void {
  for (let index = 0; index < 20; index += 1) {
    const scopes: InvalidationScope[] = index % 2 === 0
      ? [{ kind: "spaceChannel", spaceId: SPACE_ID, channelId: CHANNEL_ID }]
      : [{ kind: "spacePresence", spaceId: SPACE_ID }];
    applyScopedInvalidation(store, scopes);
  }
}

async function settle(): Promise<void> {
  await vi.runAllTimersAsync();
}

beforeEach(() => {
  vi.useFakeTimers();
  calls = [];
  vi.mocked(scopedSpacesDashboard).mockReset().mockImplementation(async () => {
    calls.push("dashboard");
    return [];
  });
  vi.mocked(loadScopedChannelMessages).mockReset().mockImplementation(async () => {
    calls.push("channel");
  });
});
afterEach(() => {
  vi.useRealTimers();
});

describe("the Spaces dashboard refresh (R3-02)", () => {
  it("costs nothing once the dashboard is gone: a burst of scoped events never recomputes it", async () => {
    const store = cachedStore();
    burst(store);
    await settle();
    expect(calls.filter((call) => call === "dashboard")).toHaveLength(0);
    expect(calls.filter((call) => call === "channel").length).toBeGreaterThan(0);
  });

  it("recomputes a shown dashboard once per burst, after the reader's channel page", async () => {
    const store = cachedStore();
    const release = leaseScopedSpacesDashboard(store);
    await settle();
    calls = [];
    burst(store);
    await settle();
    expect(calls.filter((call) => call === "dashboard")).toHaveLength(1);
    expect(calls[0]).toBe("channel");
    expect(calls.lastIndexOf("channel")).toBeLessThan(calls.indexOf("dashboard"));
    release();
  });

  it("drops a refresh still waiting when the dashboard unmounts, and a full event skips it", async () => {
    const store = cachedStore();
    const release = leaseScopedSpacesDashboard(store);
    await settle();
    calls = [];
    burst(store);
    release();
    await settle();
    applyScopedInvalidation(store, [], true);
    await settle();
    expect(calls).not.toContain("dashboard");
  });

  it("refreshes on mount, so a dashboard shown again is current", async () => {
    const store = cachedStore();
    const release = leaseScopedSpacesDashboard(store);
    await settle();
    expect(calls).toEqual(["dashboard"]);
    release();
  });
});
