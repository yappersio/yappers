import { describe, expect, it } from "vitest";

import type { ContactSnapshot, DeviceSnapshot } from "../../bridge/backend";
import { deriveDockEntityTargets, dockSystemTargets } from "./dockRegistry";

describe("Dock target registry", () => {
  it("registers only current system destinations and Activity utility", () => {
    expect(dockSystemTargets.map((target) => target.kind)).toEqual([
      "home",
      "people",
      "messages",
      "devices",
      "settings",
      "activity",
    ]);
    expect(JSON.stringify(dockSystemTargets)).not.toMatch(/spaces|files|apps/i);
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
    const targets = deriveDockEntityTargets({ contacts, devices });
    expect([...targets.keys()]).toEqual([
      "contact:accepted",
      "device:device:2",
    ]);
    expect(JSON.stringify([...targets.values()])).not.toContain("endpoint-is-not-a-target");
    expect(JSON.stringify([...targets.values()])).not.toContain("pending");
  });
});
