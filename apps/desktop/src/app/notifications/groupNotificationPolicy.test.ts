import { expect, it } from "vitest";
import { groupNotificationsSilent } from "./groupNotificationPolicy";
it("backfill and live delivery exclude muted, archived and syncing groups", () => {
  const group = { groupId: "g", archived: false, syncing: false };
  expect(groupNotificationsSilent(group, [])).toBe(false);
  expect(groupNotificationsSilent(group, ["group:g"])).toBe(true);
  expect(groupNotificationsSilent({ ...group, archived: true }, [])).toBe(true);
  expect(groupNotificationsSilent({ ...group, syncing: true }, [])).toBe(true);
  expect(groupNotificationsSilent(null, ["group:g"])).toBe(false);
});
