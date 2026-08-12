import { describe, expect, it } from "vitest";

import type {
  ContactSnapshot,
  DeviceSnapshot,
  SpaceSummary,
} from "../../bridge/backend";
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
    const spaces: SpaceSummary[] = [
      {
        spaceId: "space",
        revision: "8",
        name: "Project room",
        avatarAsset: null,
        visibility: "unlisted",
        joinPolicy: "approval_required",
        role: "member",
        usability: {
          access: "locally_usable",
          freshness: "current",
          diagnostic: null,
        },
        unread: { kind: "marker_only", reason: "retention_boundary" },
        mentionUnread: { kind: "exact", count: 2 },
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
        avatarAsset: null,
        role: "member",
        usability: {
          access: "locally_usable",
          freshness: "current",
          diagnostic: null,
        },
        unread: { kind: "marker_only", reason: "retention_boundary" },
        mentionUnread: { kind: "exact", count: 2 },
      },
      target: { kind: "route", route: "spaces" },
    });
    expect(JSON.stringify([...targets.values()])).not.toContain("endpoint-is-not-a-target");
    expect(JSON.stringify([...targets.values()])).not.toContain("pending");
  });
});
