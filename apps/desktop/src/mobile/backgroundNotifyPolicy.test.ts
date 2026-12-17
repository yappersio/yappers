import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";

import { notificationPreferencesStore } from "../app/notifications/notificationPreferences";
import { pushBackgroundPolicy, type BackgroundCopy } from "./backgroundNotifyPolicy";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../app/notifications/readAccount", () => ({
  readReadyAccount: () => ({ displayName: null, contacts: [] }),
}));

const native = vi.mocked(invoke);
const originalPreferences = notificationPreferencesStore.getState().preferences;
const copy = { untitledGroup: "Group" } as BackgroundCopy;

beforeEach(() => {
  vi.useFakeTimers();
  pushBackgroundPolicy(null, copy);
  native.mockReset().mockResolvedValue(undefined);
});

afterEach(() => {
  pushBackgroundPolicy(null, copy);
  notificationPreferencesStore.setState({ preferences: originalPreferences });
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
