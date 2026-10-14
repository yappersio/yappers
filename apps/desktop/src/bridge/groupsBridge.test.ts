import { describe, expect, it } from "vitest";
import { invalidatesGroups } from "./groupsBridge";

describe("group invalidation routing", () => {
  it("wakes list and account snapshots without guessing a target kind", () => {
    expect(invalidatesGroups([{ kind: "spaceList" }], "group")).toBe(true);
    expect(invalidatesGroups([{ kind: "account" }], "group")).toBe(true);
  });
  it("keeps a late room event scoped to its selection", () => {
    expect(invalidatesGroups([{ kind: "space", spaceId: "other" }], "group")).toBe(false);
    expect(invalidatesGroups([{ kind: "spaceChannel", spaceId: "group", channelId: "text" }], "group")).toBe(true);
    expect(invalidatesGroups([{ kind: "spacePresence", spaceId: "group" }])).toBe(true);
    expect(invalidatesGroups([{ kind: "activity" }])).toBe(false);
  });
});
