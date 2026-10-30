import { expect, it } from "vitest";
import { takeRingNotification } from "./groupVoice";

it("notifies once per ring with only one video upgrade despite camera toggles", () => {
  const seen = new Map<string, boolean>();
  expect([false, false, true, false, true, false].map(video =>
    takeRingNotification(seen, "ring1", video))).toEqual([true, false, true, false, false, false]);
  expect(takeRingNotification(seen, "ring2", true)).toBe(true);
  expect(takeRingNotification(seen, "ring2", false)).toBe(false);
  for (let i = 0; i < 100; i++) takeRingNotification(seen, `next${i}`, false);
  expect(seen.size).toBe(64);
});
