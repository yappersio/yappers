import { describe, expect, it } from "vitest";

import type { ContactSnapshot, DeviceSnapshot } from "../../bridge/backend";
import { deriveDeviceDockTargets, dockSystemTargets } from "./dockRegistry";

describe("Dock target registry", () => {
  it("registers only current system destinations and Activity utility", () => {
    expect(dockSystemTargets.map((target) => target.kind)).toEqual([
      "home",
      "people",
      "devices",
      "settings",
      "activity",
    ]);
    expect(JSON.stringify(dockSystemTargets)).not.toMatch(
      /spaces|files|apps|messages/i,
    );
  });

  it("keys device targets by id and generation without contact destinations", () => {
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
    const targets = deriveDeviceDockTargets({ contacts, devices });
    expect([...targets.keys()]).toEqual(["device:device:2"]);
    expect(JSON.stringify([...targets.values()])).not.toContain("endpoint-is-not-a-target");
    expect(JSON.stringify([...targets.values()])).not.toContain("accepted");
    expect(JSON.stringify([...targets.values()])).not.toContain("pending");
  });
});
