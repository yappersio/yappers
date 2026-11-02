import { afterEach, expect, it, vi } from "vitest";
vi.mock("./deviceInboxDatabase", () => ({
  readDeviceInbox: async () => undefined,
  writeDeviceInbox: async () => {},
}));
import { createHarness, NOW } from "./notificationHarness";
import {
  ALICE,
  GENERAL,
  RANDOM,
  ME,
  SPACE,
  directMessage,
  scopedMessage,
} from "./notificationFixtures";
import { installInboxDelivery, publishInboxEvent } from "./inboxPublisher";
import { activateInbox, flushInboxWrites, inboxStore } from "./inboxStore";
import { createInboxDeliverySink } from "./inboxDeliverySink";
import {
  DEFAULT_NOTIFICATION_PREFERENCES,
  notificationPreferencesStore,
} from "./notificationPreferences";
import { DEFAULT_INBOX_PREFERENCES } from "./inboxRegistry";
import { inboxPreferencesStore } from "./inboxPreferences";
const cleanups: (() => void)[] = [];
afterEach(async () => {
  cleanups.splice(0).forEach((stop) => stop());
  await flushInboxWrites();
  await activateInbox(null);
  vi.useRealTimers();
});
it.each(
  [true, false]
    .flatMap((focused) => ["channel", "direct"].map((kind) => ({ focused, kind, mention: false })))
    .concat([false, true].map((focused) => ({ focused, kind: "channel", mention: true }))),
)(
  "production emit matches master subject/coalescing/focus: $kind focused=$focused",
  async ({ focused, kind, mention }) => {
    vi.useFakeTimers();
    vi.setSystemTime(NOW);
    notificationPreferencesStore.setState({ preferences: DEFAULT_NOTIFICATION_PREFERENCES });
    inboxPreferencesStore.setState({ preferences: DEFAULT_INBOX_PREFERENCES });
    await activateInbox(ME);
    const reference = createHarness(),
      real = createHarness();
    const calls = vi.fn();
    const deliver = createInboxDeliverySink({
      accountId: ME,
      current: () => true,
      preferences: () => real.preferences.getState().preferences,
      visualNotice: vi.fn(),
      locale: () => "en",
      environment: real.deps.environment,
      sounds: real.sounds,
      notifier: { show: (notice) => calls(notice) },
      mobile: false,
    });
    cleanups.push(installInboxDelivery(deliver));
    real.deps.emit = (event, delivery, notice) =>
      publishInboxEvent(ME, event, delivery, notice ?? undefined);
    for (const harness of [reference, real]) {
      await harness.start();
      cleanups.push(() => harness.engine.stop());
      harness.world.focused = focused;
      if (kind === "channel") {
        harness.world.pages.set(`${SPACE}/${GENERAL}`, [
          scopedMessage({ text: "baseline", createdAtMs: NOW - 2000 }),
        ]);
        harness.world.focused = true;
        harness.world.open = { kind: "channel", spaceId: SPACE, channelId: GENERAL };
        await harness.emit([{ kind: "spaceChannel", spaceId: SPACE, channelId: GENERAL }]);
        harness.world.focused = focused;
        harness.world.open = mention
          ? { kind: "channel", spaceId: SPACE, channelId: RANDOM }
          : null;
        harness.world.pages.set(
          `${SPACE}/${GENERAL}`,
          [3, 2, 1].map((i) =>
            scopedMessage({ text: `${mention ? "@Caner " : ""}burst ${i}`, createdAtMs: NOW + i }),
          ),
        );
        await harness.emit([{ kind: "spaceChannel", spaceId: SPACE, channelId: GENERAL }]);
      } else {
        harness.world.directPages.set(
          ALICE,
          [3, 2, 1].map((i) =>
            directMessage({
              archiveSeq: String(i),
              text: `burst ${i}`,
              createdAtMs: NOW + i,
            }),
          ),
        );
        await harness.emit([{ kind: "conversation", peerAccountId: ALICE }]);
      }
    }
    await vi.advanceTimersByTimeAsync(400);
    expect(calls).toHaveBeenCalledTimes(1);
    const { target: _target, history, ...words } = calls.mock.calls[0][0];
    expect(history).toEqual({ accountId: ME, target: kind === "channel"
      ? { kind: "channel", spaceId: SPACE, channelId: GENERAL }
      : { kind: "direct", peerAccountId: ALICE } });
    expect(words).toEqual(reference.notifier.show.mock.calls[0][0]);
    expect(words.body).toContain("burst 3");
    expect(real.sounds.play.mock.calls).toEqual(reference.sounds.play.mock.calls);
    expect(inboxStore.getState().document.items).toHaveLength(mention ? 1 : 0);
  },
);
it("only DM replies to the reader enter the bell", async () => {
  const harness = createHarness();
  const events = vi.fn();
  harness.deps.emit = events;
  await harness.start();
  cleanups.push(() => harness.engine.stop());
  for (const [sequence, mentionsReader] of [
    [1, false],
    [2, true],
  ] as const) {
    harness.world.directPages.set(ALICE, [
      directMessage({
        archiveSeq: String(sequence),
        replyTo: { mentionsReader } as NonNullable<ReturnType<typeof directMessage>["replyTo"]>,
      }),
    ]);
    await harness.emit([{ kind: "conversation", peerAccountId: ALICE }]);
  }
  expect(events.mock.calls.map((call) => call[0].kind)).toEqual(["directMessage", "reply"]);
});
