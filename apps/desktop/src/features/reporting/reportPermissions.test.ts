import { expect, it } from "vitest";
import { reportInvalidationSpace } from "./reportPermissions";
it("the queue/inbox contract ignores attachment, call, governance and channel scopes", () => {
  expect(reportInvalidationSpace({ kind: "space", spaceId: "a" })).toBeNull();
  expect(reportInvalidationSpace({ kind: "spaceChannel", spaceId: "a", channelId: "c" })).toBeNull();
  expect(reportInvalidationSpace({ kind: "spacePresence", spaceId: "a" })).toBeNull();
  expect(reportInvalidationSpace({ kind: "spaceMemberProfiles", spaceId: "a", accountIds: null })).toBeNull();
  expect(reportInvalidationSpace({ kind: "spaceReports", spaceId: "b" })).toBe("b");
});
