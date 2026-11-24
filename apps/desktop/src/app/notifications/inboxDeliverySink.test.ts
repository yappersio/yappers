import { expect, it, vi } from "vitest";
import { createHarness } from "./notificationHarness";
import { createInboxDeliverySink } from "./inboxDeliverySink";
import type { InboxItem } from "./inboxModel";
it.each([
  ["en", "Unknown person"],
  ["tr", "Bilinmeyen ki\u015fi"],
])("unknown OS requesters have a localized name in %s", (locale, name) => {
  const harness = createHarness();
  harness.world.focused = false;
  const show = vi.fn();
  const sink = createInboxDeliverySink({
    accountId: "owner",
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

it.each(["friend", "reply", "invite"])(
  "focused %s toasts except at its viewed destination",
  (kind) => {
    const harness = createHarness();
    harness.world.focused = true;
    let path = "/settings/about";
    harness.deps.environment.pathname = () => path;
    const show = vi.fn();
    const sink = createInboxDeliverySink({
    accountId: "owner",
      current: () => true,
      preferences: () => harness.preferences.getState().preferences,
      visualNotice: vi.fn(),
      locale: () => "en",
      environment: harness.deps.environment,
      sounds: harness.sounds,
      notifier: { show },
      mobile: false,
    });
    const item: InboxItem = {
      id: "notice",
      at: Date.now(),
      actor: "Aiko",
      context: "",
      kind: kind === "friend" ? "friendRequest" : kind === "reply" ? "reply" : "spaceInvite",
      source:
        kind === "friend"
          ? { type: "friend", peer: "a", requestId: "r" }
          : kind === "reply"
            ? { type: "direct", peer: "a", sequence: "1", createdAt: 1 }
            : { type: "invite", peer: "a", sequence: "1", createdAt: 1, space: null },
      count: 1,
      receipts: ["notice"],
      acknowledgedAt: null,
      outcome: null,
      ext: {},
    };
    sink(item, { toast: true, sound: "friendRequest" });
    expect(show).toHaveBeenCalledTimes(1);
    path = "/people";
    harness.world.open = { kind: "direct", peerAccountId: "a" };
    sink(item, { toast: true, sound: "friendRequest" });
    expect(show).toHaveBeenCalledTimes(1);
    expect(harness.sounds.play).toHaveBeenCalledTimes(2);
  },
);

it.each(["en", "tr"] as const)("keeps the buddy OS body in %s without adding row context", async (locale) => {
  const harness = createHarness();
  harness.world.focused = false;
  const show = vi.fn();
  const { inboxCopy } = await import("./inboxCopy");
  const sink = createInboxDeliverySink({
    accountId: "owner",
    current: () => true,
    preferences: () => harness.preferences.getState().preferences,
    visualNotice: vi.fn(), locale: () => locale,
    environment: harness.deps.environment, sounds: harness.sounds,
    notifier: { show }, mobile: false,
  });
  const item: InboxItem = {
    id: "buddy", kind: "buddyPicked", at: Date.now(), actor: "Aiko", context: "",
    source: { type: "buddy", peer: "a" }, ext: {}, count: 1,
    receipts: ["buddy"], acknowledgedAt: null, outcome: null,
  };
  sink(item, undefined);
  expect(show.mock.calls[0][0].body).toBe(inboxCopy(locale).buddyNotificationBody);
});
