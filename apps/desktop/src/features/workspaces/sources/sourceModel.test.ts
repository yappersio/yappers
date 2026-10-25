import { describe, expect, it } from "vitest";
import { sourceAvailability, scopedSourceIds } from "./sourceModel";

describe("Workspace source resolution", () => {
  it("does not display deleted or blocked DMs", () => {
    const source = { kind: "dm", peerId: "peer" } as const;
    expect(sourceAvailability(source, { contacts: [] })).toBe("unavailable");
    expect(sourceAvailability(source, { contacts: [{ accountId: "peer", state: "blocked" }] })).toBe("blocked");
    expect(sourceAvailability(source, { contacts: [{ accountId: "peer", state: "accepted" }] })).toBe("ready");
  });
  it("distinguishes pending membership from authoritative revocation", () => {
    const source = { kind: "channel", spaceId: "space", channelId: "channel" } as const;
    expect(sourceAvailability(source, { contacts: [] })).toBe("loading");
    expect(sourceAvailability(source, { contacts: [], spaces: [] })).toBe("unavailable");
    const spaces = [{ spaceId: "space", isMember: true, isOwner: false, archived: false }];
    expect(sourceAvailability(source, { contacts: [], spaces })).toBe("loading");
    expect(sourceAvailability(source, { contacts: [], spaces, channels: [] })).toBe("unavailable");
    expect(sourceAvailability(source, { contacts: [], spaces, channels: [{ channelId: "channel" }] })).toBe("ready");
    expect(sourceAvailability(source, { contacts: [], spaces: [{ ...spaces[0], archived: true }], channels: [{ channelId: "channel" }] })).toBe("unavailable");
  });
  it("applies the same permission state to Pins and Files", () => {
    const source = { kind: "files", source: { kind: "group", groupId: "group", channelId: "channel" } } as const;
    expect(scopedSourceIds(source)).toEqual({ spaceId: "group", channelId: "channel" });
    expect(sourceAvailability(source, { contacts: [], groups: [{ groupId: "group", syncing: false, archived: true }], channels: [{ channelId: "channel" }] })).toBe("unavailable");
  });
});
