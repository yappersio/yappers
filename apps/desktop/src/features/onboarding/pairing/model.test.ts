import { describe, expect, it } from "vitest";

import type { ApprovedPairingResponse } from "../../../bridge/backend";
import {
  approvedPairingDevice,
  formatPairingCountdown,
  pairingExpiryAnnouncement,
  pairingFailureCode,
  pairingSecondsLeft,
} from "./model";

describe("pairing presentation model", () => {
  it("derives bounded countdown from backend expiry", () => {
    expect(pairingSecondsLeft(61_001, 1_000)).toBe(61);
    expect(formatPairingCountdown(61)).toBe("1:01");
    expect(pairingSecondsLeft(1_000, 1_001)).toBe(0);
    expect(formatPairingCountdown(-1)).toBe("0:00");
  });

  it("preserves exact safe backend failure codes", () => {
    expect(pairingFailureCode("timed_out")).toBe("timed_out");
    expect(pairingFailureCode("source_unavailable")).toBe(
      "source_unavailable",
    );
    expect(pairingFailureCode("interrupted")).toBe("interrupted");
    expect(pairingFailureCode("failed")).toBe("failed");
  });

  it("announces bounded expiry thresholds without per-second chatter", () => {
    expect(pairingExpiryAnnouncement(61)).toBeNull();
    expect(pairingExpiryAnnouncement(60)).toBe("one_minute");
    expect(pairingExpiryAnnouncement(30)).toBe("thirty_seconds");
    expect(pairingExpiryAnnouncement(10)).toBe("ten_seconds");
    expect(pairingExpiryAnnouncement(0)).toBe("expired");
  });

  it("uses approved response identity and reconciles it to snapshot", () => {
    const response = approvedResponse();
    expect(approvedPairingDevice(response)).toEqual({
      deviceId: "paired-device",
      deviceGeneration: 3,
      presentInSnapshot: true,
    });

    response.snapshot.account = { state: "uninitialized", pairing: null };
    expect(approvedPairingDevice(response)).toEqual({
      deviceId: "paired-device",
      deviceGeneration: 3,
      presentInSnapshot: false,
    });
  });
});

function approvedResponse(): ApprovedPairingResponse {
  return {
    pairedDeviceId: "paired-device",
    pairedDeviceGeneration: 3,
    snapshot: {
      revision: 9,
      backend: {
        storeOpen: true,
        schemaVersion: 1,
        supportedSchemaVersion: 1,
        contentStorageDegraded: false,
        network: { state: "ready" },
        mailbox: { state: "ready" },
      },
      account: {
        state: "ready",
        accountId: "account-id",
        deviceId: "owner-device",
        deviceGeneration: 1,
        profile: null,
        friendInvite: null,
        contacts: [],
        devices: {
          manifestId: "manifest-id",
          items: [
            {
              deviceId: "paired-device",
              deviceGeneration: 3,
              status: "active",
              isLocal: false,
              irohEndpointId: null,
              name: null, platform: null, addedAtMs: null, lastActiveAtMs: null, unused: false, inactive: false,
            },
          ],
        },
        isAdmin: true,
        backupPending: false,
      },
    },
  };
}
