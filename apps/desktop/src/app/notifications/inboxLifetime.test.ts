import { expect, it, vi } from "vitest";
import { createInboxLifetimeGuard, inboxLifetimeKey } from "./inboxLifetime";
it("uninitialized clears once per episode; a new device has a new notification-owner key", () => {
  const discard = vi.fn(),
    observe = createInboxLifetimeGuard(discard);
  observe(null);
  observe(null);
  expect(discard).toHaveBeenCalledTimes(1);
  const first = { accountId: "a", deviceId: "one", deviceGeneration: 1 };
  observe(first);
  observe(first);
  const second = { ...first, deviceGeneration: 2 };
  expect(inboxLifetimeKey(second)).not.toBe(inboxLifetimeKey(first));
  observe(second);
  expect(discard).toHaveBeenLastCalledWith("a");
  observe(null);
  observe(null);
  expect(discard).toHaveBeenCalledTimes(3);
});
