import { describe, expect, it } from "vitest";

import type { ContactSnapshot, DeviceSnapshot } from "../../bridge/backend";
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

  it("registers accepted contacts and generation-bound devices only", () => {
    const contacts: ContactSnapshot[] = [
      {
        accountId: "pending",
        state: "pending",
        requestId: "request",
        profile: null,
        canAccept: true,
        canIgnore: true,
        canBlock: true,
      },
      {
        accountId: "accepted",
        state: "accepted",
        requestId: null,
        profile: null,
        canAccept: false,
        canIgnore: false,
        canBlock: true,
      },
    ];
    const devices: DeviceSnapshot[] = [
      {
        deviceId: "device",
        deviceGeneration: 2,
        status: "inactive",
        isLocal: false,
        irohEndpointId: "endpoint-is-not-a-target",
      },
    ];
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
      },
    ];
    const targets = deriveDockEntityTargets({ contacts, devices, spaces });
    expect([...targets.keys()]).toEqual([
      "contact:accepted",
      "device:device:2",
      "space:space",
    ]);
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
    expect(JSON.stringify([...targets.values()])).not.toContain("endpoint-is-not-a-target");
    expect(JSON.stringify([...targets.values()])).not.toContain("pending");
  });
});
