import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";

import { spaceSummary } from "../app/notifications/notificationFixtures";
import { notificationPreferencesStore } from "../app/notifications/notificationPreferences";
import { SCOPED_SPACE_LIST_KEY } from "../features/scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../features/scopedSpaces/scopedSpaceQueryStore";
import { backgroundPolicy, pushBackgroundPolicy, type BackgroundCopy } from "./backgroundNotifyPolicy";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../app/notifications/readAccount", () => ({
  readReadyAccount: () => ({ displayName: null, contacts: [] }),
}));

const native = vi.mocked(invoke);
const originalPreferences = notificationPreferencesStore.getState().preferences;
const originalEntries = scopedSpaceQueryStore.getState().entries;
const copy = { untitledGroup: "Group" } as BackgroundCopy;

beforeEach(() => {
  vi.useFakeTimers();
  pushBackgroundPolicy(null, copy);
  native.mockReset().mockResolvedValue(undefined);
});

afterEach(() => {
  pushBackgroundPolicy(null, copy);
  notificationPreferencesStore.setState({ preferences: originalPreferences });
  scopedSpaceQueryStore.setState({ entries: originalEntries });
  vi.useRealTimers();
});

it("retries failed publication with the current timed mutes and remembers success", async () => {
  const channel = "space/channel";
  notificationPreferencesStore.setState({
    preferences: {
      ...originalPreferences,
      mutedChannels: [channel],
      mutedUntil: { [`channel:${channel}`]: Date.now() + 1 },
    },
  });
  native.mockRejectedValueOnce("background_policy_publication_failed");
  pushBackgroundPolicy("account", copy);
  pushBackgroundPolicy("account", copy);
  expect(native).toHaveBeenCalledTimes(1);
  expect(native).toHaveBeenLastCalledWith("set_background_notify_policy", {
    policy: expect.objectContaining({ mutedChannels: [channel] }),
  });

  await Promise.resolve();
  await vi.runAllTimersAsync();
  expect(native).toHaveBeenCalledTimes(2);
  expect(native).toHaveBeenLastCalledWith("set_background_notify_policy", {
    policy: expect.objectContaining({ mutedChannels: [] }),
  });
  pushBackgroundPolicy("account", copy);
  expect(native).toHaveBeenCalledTimes(2);
});

it("drops a failed generation when a newer account or a clear takes over", async () => {
  let rejectOld!: (reason: string) => void;
  native.mockImplementationOnce(() => new Promise((_, reject) => { rejectOld = reject; }));
  pushBackgroundPolicy("old", copy);
  pushBackgroundPolicy("current", copy);
  rejectOld("background_policy_publication_failed");
  await vi.runAllTimersAsync();
  expect(native).toHaveBeenCalledTimes(2);
  expect(native).toHaveBeenLastCalledWith("set_background_notify_policy", {
    policy: expect.objectContaining({ accountId: "current" }),
  });

  native.mockRejectedValueOnce("background_policy_publication_failed");
  pushBackgroundPolicy("departing", copy);
  await Promise.resolve();
  pushBackgroundPolicy(null, copy);
  await vi.runAllTimersAsync();
  expect(native).toHaveBeenCalledTimes(4);
  expect(native).toHaveBeenLastCalledWith("set_background_notify_policy", { policy: null });
});

it("coalesces repeated snapshots while a bounded retry is pending", async () => {
  native.mockRejectedValue("background_policy_publication_failed");
  pushBackgroundPolicy("account", copy);
  await Promise.resolve();
  pushBackgroundPolicy("account", copy);
  expect(native).toHaveBeenCalledTimes(1);

  await vi.runAllTimersAsync();
  expect(native).toHaveBeenCalledTimes(4);

  native.mockResolvedValue(undefined);
  pushBackgroundPolicy("account", copy);
  expect(native).toHaveBeenCalledTimes(5);
});

it("sends deadlines and the level to restore while the webview is paused", () => {
  const until = Date.now() + 60_000;
  scopedSpaceQueryStore.setState({
    entries: {
      [SCOPED_SPACE_LIST_KEY]: {
        kind: "spaceList", status: "ready", requestGeneration: 0, errorCode: null,
        spaces: [spaceSummary({ spaceId: "space" })], syncing: [],
      },
    },
  });
  const mutedUntil = { "space:space": until, "channel:space/c": until, "chat:dm:peer": until };
  notificationPreferencesStore.setState({
    preferences: { ...originalPreferences, mutedSpaces: ["space"], mutedChannels: ["space/c"], mutedUntil },
  });
  expect(backgroundPolicy("account", copy)).toMatchObject({
    mutedSpaces: ["space"], mutedChannels: ["space/c"], mutedChats: ["dm:peer"],
    mutedUntil, levels: { space: "all" },
  });
});

it("visits mute lists linearly and preserves every active choice", () => {
  function visits(size: number) {
    let reads = 0;
    const watch = (choices: string[]) => new Proxy(choices, {
      get(target, property, receiver) {
        if (typeof property === "string" && /^\d+$/.test(property)) reads += 1;
        return Reflect.get(target, property, receiver);
      },
    });
    const spaces = Array.from({ length: size }, (_, i) => `space-${i}`);
    const channels = spaces.map(space => `${space}/channel`);
    scopedSpaceQueryStore.setState({
      entries: {
        [SCOPED_SPACE_LIST_KEY]: {
          kind: "spaceList",
          status: "ready",
          requestGeneration: 0,
          errorCode: null,
          spaces: spaces.map(spaceId => spaceSummary({ spaceId })),
          syncing: [],
        },
      },
    });
    notificationPreferencesStore.setState({
      preferences: {
        ...originalPreferences,
        mutedSpaces: watch(spaces),
        mutedChannels: watch(channels),
        mutedUntil: {
          "space:space-0": Date.now(),
          "channel:space-0/channel": Date.now(),
        },
      },
    });
    const policy = backgroundPolicy("account", copy);
    expect(policy?.mutedSpaces).toEqual(spaces.slice(1));
    expect(policy?.mutedChannels).toEqual(channels.slice(1));
    expect(policy?.levels[spaces[0]]).toBe("all");
    expect(spaces.slice(1).every(space => policy?.levels[space] === "all")).toBe(true);
    return reads;
  }
  const small = visits(64);
  const large = visits(128);
  expect(large).toBeLessThanOrEqual(2 * small);
  expect(large).toBeLessThanOrEqual(4 * 128);
});
