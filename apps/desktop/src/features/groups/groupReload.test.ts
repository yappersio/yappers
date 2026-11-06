import { describe, expect, it } from "vitest";

import { groupReloadFor, mergeGroupReload } from "./groupReload";

const groups = [{ groupId: "group" }];
const event = (scopes: Parameters<typeof groupReloadFor>[0]["scopes"], full = false) => ({ full, scopes });

describe("groupReloadFor", () => {
  it("reads everything again after a full event, an account change or a Space list change", () => {
    expect(groupReloadFor(event([], true), groups)).toBe("all");
    expect(groupReloadFor(event([{ kind: "account" }]), groups)).toBe("all");
    expect(groupReloadFor(event([{ kind: "spaceList" }]), groups)).toBe("all");
  });

  it("reads everything again when a group itself changed", () => {
    expect(groupReloadFor(event([{ kind: "spaceChannel", spaceId: "group", channelId: "text" }]), groups)).toBe("all");
    expect(groupReloadFor(event([{ kind: "space", spaceId: "group" }]), groups)).toBe("all");
    expect(groupReloadFor(event([{ kind: "spacePresence", spaceId: "group" }]), groups)).toBe("all");
    expect(groupReloadFor(event([{ kind: "spaceMemberProfiles", spaceId: "group", accountIds: null }]), groups)).toBe("all");
  });

  it("reads only the Spaces' summary when a Space that is not a group changed", () => {
    expect(groupReloadFor(event([{ kind: "spaceChannel", spaceId: "other", channelId: "general" }]), groups)).toBe("spaces");
    expect(groupReloadFor(event([{ kind: "space", spaceId: "other" }]), groups)).toBe("spaces");
  });

  it("reads nothing for another Space's presence or cards, or for DM news", () => {
    expect(groupReloadFor(event([{ kind: "spacePresence", spaceId: "other" }]), groups)).toBeNull();
    expect(groupReloadFor(event([{ kind: "spaceMemberProfiles", spaceId: "other", accountIds: ["a"] }]), groups)).toBeNull();
    expect(groupReloadFor(event([{ kind: "conversation", peerAccountId: "peer" }, { kind: "activity" }]), groups)).toBeNull();
  });

  it("keeps the wider of two waiting reloads", () => {
    expect(mergeGroupReload(null, "spaces")).toBe("spaces");
    expect(mergeGroupReload("spaces", "all")).toBe("all");
    expect(mergeGroupReload("all", "spaces")).toBe("all");
  });
});
