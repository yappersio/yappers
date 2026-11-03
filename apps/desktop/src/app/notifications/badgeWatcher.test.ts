import { dmSummaryStore } from "../../features/messages/useDmSummaries";
import { acceptDmSummary } from "../../features/messages/dmSummaryModel";
import { afterEach, describe, expect, it } from "vitest";

import { createHarness } from "./notificationHarness";
import { ME, ALICE, GENERAL, RANDOM, SPACE, VOICE, channelSummary, directMessage } from "./notificationFixtures";

function lastCount(harness: ReturnType<typeof createHarness>): number | undefined {
  return harness.badge.update.mock.calls.at(-1)?.[0] as number | undefined;
}

afterEach(() => dmSummaryStore.setState({ accountId: null, entries: {} }));

describe("the unread badge", () => {
  it("starts from what is already unread", async () => {
    const harness = createHarness({
      channels: [channelSummary({ channelId: GENERAL, unreadCount: 4 })],
    });
    await harness.start();
    expect(lastCount(harness)).toBe(4);
  });

  it("follows the channel lists as messages arrive and are read", async () => {
    const harness = createHarness();
    await harness.start();
    expect(lastCount(harness)).toBe(0);
    harness.setChannels(SPACE, [
      channelSummary({ channelId: GENERAL, unreadCount: 2 }),
      channelSummary({ channelId: RANDOM, name: "random", unreadCount: 1 }),
    ]);
    expect(lastCount(harness)).toBe(3);
    harness.setChannels(SPACE, [
      channelSummary({ channelId: GENERAL, unreadCount: 0 }),
      channelSummary({ channelId: RANDOM, name: "random", unreadCount: 0 }),
    ]);
    expect(lastCount(harness)).toBe(0);
  });

  it("leaves out voice channels", async () => {
    const harness = createHarness();
    await harness.start();
    harness.setChannels(SPACE, [
      channelSummary({ channelId: GENERAL, unreadCount: 1 }),
      channelSummary({ channelId: VOICE, channelType: "voice", unreadCount: 6 }),
    ]);
    expect(lastCount(harness)).toBe(1);
  });

  it("counts cold summaries without timelines and survives their eviction, read updates and account switches", async () => {
    const harness = createHarness();
    const page = { revision: 1, messages: [directMessage({ archiveSeq: "8" }), directMessage({ archiveSeq: "7" })],
      readThroughSeq: "7", readThroughCreatedAtMs: null, nextBeforeSeq: null };
    dmSummaryStore.setState({ accountId: ME, entries: acceptDmSummary({}, ALICE, page) });
    await harness.start();
    expect(lastCount(harness)).toBe(1);
    // No conversation load can be required to restore or keep this badge.
    dmSummaryStore.setState({ entries: acceptDmSummary(dmSummaryStore.getState().entries, ALICE,
      { ...page, revision: 2, readThroughSeq: "8" }) });
    expect(lastCount(harness)).toBe(0);
    dmSummaryStore.setState({ accountId: "another-account", entries: acceptDmSummary({}, ALICE, page) });
    expect(lastCount(harness)).toBe(0);
  });

  it("drops a muted Space and a muted channel from the count, and brings them back", async () => {
    const harness = createHarness({
      channels: [
        channelSummary({ channelId: GENERAL, unreadCount: 2 }),
        channelSummary({ channelId: RANDOM, name: "random", unreadCount: 5 }),
      ],
    });
    await harness.start();
    expect(lastCount(harness)).toBe(7);
    harness.preferences.getState().setChannelMuted(SPACE, RANDOM, true);
    expect(lastCount(harness)).toBe(2);
    harness.preferences.getState().setSpaceMuted(SPACE, true);
    expect(lastCount(harness)).toBe(0);
    harness.preferences.getState().setSpaceMuted(SPACE, false);
    harness.preferences.getState().setChannelMuted(SPACE, RANDOM, false);
    expect(lastCount(harness)).toBe(7);
  });

  it("keeps counting under Do Not Disturb", async () => {
    const harness = createHarness({ channels: [channelSummary({ channelId: GENERAL, unreadCount: 3 })] });
    await harness.start();
    harness.preferences.getState().update({ doNotDisturb: true });
    expect(lastCount(harness)).toBe(3);
  });

  it("has the icon written anew when the window is shown again, and only while the run lasts", async () => {
    const harness = createHarness({ channels: [channelSummary({ channelId: GENERAL, unreadCount: 3 })] });
    await harness.start();
    expect(harness.badge.refresh).not.toHaveBeenCalled();
    harness.showWindow();
    expect(harness.badge.refresh).toHaveBeenCalledTimes(1);
    harness.engine.stop();
    harness.showWindow();
    expect(harness.badge.refresh).toHaveBeenCalledTimes(1);
  });

  it("clears the icon when the run stops, and stops following", async () => {
    const harness = createHarness({ channels: [channelSummary({ channelId: GENERAL, unreadCount: 3 })] });
    await harness.start();
    harness.engine.stop();
    expect(harness.badge.clear).toHaveBeenCalledTimes(1);
    const updates = harness.badge.update.mock.calls.length;
    harness.setChannels(SPACE, [channelSummary({ channelId: GENERAL, unreadCount: 9 })]);
    expect(harness.badge.update).toHaveBeenCalledTimes(updates);
  });
});
