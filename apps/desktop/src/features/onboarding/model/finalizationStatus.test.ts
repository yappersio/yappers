import { describe, expect, it } from "vitest";

import type { AppSnapshot } from "../../../bridge/backend";
import { deriveFinalizationStatus } from "./finalizationStatus";

function readySnapshot(
  overrides: Partial<AppSnapshot["backend"]> = {},
): AppSnapshot {
  return {
    revision: 4,
    backend: {
      storeOpen: true,
      schemaVersion: 1,
      supportedSchemaVersion: 1,
      contentStorageDegraded: false,
      network: { state: "starting" },
      ...overrides,
      mailbox: overrides.mailbox ?? { state: "ready" },
    },
    account: {
      state: "ready",
      accountId: "account-a",
      deviceId: "device-a",
      deviceGeneration: 2,
      profile: null,
      friendInvite: null,
      contacts: [],
      devices: {
        manifestId: "manifest-a",
        items: [
          {
            deviceId: "device-a",
            deviceGeneration: 2,
            status: "active",
            isLocal: true,
            irohEndpointId: null,
            name: null, platform: null, addedAtMs: null, lastActiveAtMs: null, unused: false, inactive: false,
          },
        ],
      },
      isAdmin: true,
      backupPending: false,
    },
  };
}

describe("deriveFinalizationStatus", () => {
  it("reports only observable ready snapshot facts", () => {
    expect(deriveFinalizationStatus(readySnapshot())).toEqual({
      identity: "ready",
      device: "secured",
      storage: "ready",
      network: "starting",
    });
  });

  it("keeps degraded storage and network failure distinct", () => {
    expect(
      deriveFinalizationStatus(
        readySnapshot({
          contentStorageDegraded: true,
          network: { state: "error" },
        }),
      ),
    ).toMatchObject({
      storage: "degraded",
      network: "error",
    });
  });

  it("does not infer a secured device from a mismatched manifest row", () => {
    const snapshot = readySnapshot();
    if (snapshot.account.state !== "ready") throw new Error("fixture");
    snapshot.account.devices.items[0] = {
      ...snapshot.account.devices.items[0],
      deviceGeneration: 1,
    };

    expect(deriveFinalizationStatus(snapshot)?.device).toBe("attention");
  });

  it("does not produce finalization state before account readiness", () => {
    const snapshot = readySnapshot();
    snapshot.account = { state: "uninitialized", pairing: null };

    expect(deriveFinalizationStatus(snapshot)).toBeNull();
  });
});
