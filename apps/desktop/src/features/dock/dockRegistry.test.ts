import { describe, expect, it } from "vitest";

import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { deriveDockEntityTargets, dockSystemTargets } from "./dockRegistry";

describe("Dock target registry", () => {
  it("registers only current system destinations and Activity utility", () => {
    expect(dockSystemTargets.map((target) => target.kind)).toEqual([
      "home",
      "people",
      "messages",
      "spaces",
      "devices",
      "settings",
      "activity",
    ]);
    expect(JSON.stringify(dockSystemTargets)).not.toMatch(/files|apps/i);
  });

  it("registers Spaces only (D12 as amended)", () => {
    const spaces: ScopedSpaceSummary[] = [
      {
        spaceId: "space",
        name: "Project room",
        ownerAccountId: "accepted",
        isOwner: false,
        isMember: true,
        permissions: ["send_message", "view_channel"],
        isAdmin: false,
        channelCount: 2,
        avatar: null,
        archived: false,
        updateRequired: false,
      },
    ];
    const targets = deriveDockEntityTargets({ spaces });
    expect([...targets.keys()]).toEqual(["space:space"]);
    expect(targets.get("space:space")).toMatchObject({
      kind: "space",
      ref: { kind: "space", spaceId: "space" },
      space: {
        name: "Project room",
        avatar: null,
        isOwner: false,
      },
      target: { kind: "route", route: "spaces" },
    });
  });
});
