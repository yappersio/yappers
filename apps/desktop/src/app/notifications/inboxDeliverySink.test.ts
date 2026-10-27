import { expect, it, vi } from "vitest";
import { createHarness } from "./notificationHarness";
import { createInboxDeliverySink } from "./inboxDeliverySink";
import type { InboxItem } from "./inboxModel";
it.each([
  ["en", "Someone"],
  ["tr", "Birisi"],
])("unknown OS requesters have a localized name in %s", (locale, name) => {
  const harness = createHarness();
  harness.world.focused = false;
  const show = vi.fn();
  const sink = createInboxDeliverySink({
    current: () => true,
    preferences: () => harness.preferences.getState().preferences,
    visualNotice: vi.fn(),
    locale: () => locale,
    environment: harness.deps.environment,
    sounds: harness.sounds,
    notifier: { show },
    mobile: false,
  });
  const item: InboxItem = {
    id: "join",
    kind: "joinRequest",
    at: Date.now(),
    actor: "",
    context: "Space",
    source: { type: "join", peer: "unknown", space: "s", requestedAt: 1 },
    ext: {},
    count: 1,
    receipts: ["join"],
    acknowledgedAt: null,
    outcome: null,
  };
  sink(item, undefined);
  expect(show.mock.calls[0][0].title).toContain(name);
});
