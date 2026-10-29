import { describe, expect, it } from "vitest";

import type {
  DeviceRevokeResponse,
  DeviceSnapshot,
} from "../../bridge/backend";
import {
  canRevokeDevice,
  revokeNote,
  revokeProjectionDegraded,
  revokeResponseMatchesTarget,
} from "./governanceModel";

describe("device governance model", () => {
  it("allows revoke only for an exact active remote generation with admin", () => {
    expect(canRevokeDevice(device("active", false), true)).toBe(true);
    expect(canRevokeDevice(device("active", true), true)).toBe(false);
    expect(canRevokeDevice(device("revoked", false), true)).toBe(false);
    expect(canRevokeDevice(device("inactive", false), true)).toBe(false);
    expect(canRevokeDevice(device("conflict", false), true)).toBe(false);
    expect(canRevokeDevice(device("active", false), false)).toBe(false);
  });

  it("names why the panel offers no revoke button", () => {
    expect(revokeNote(device("active", false), true)).toBe("revoke");
    // The device in use never revokes itself, admin or not.
    expect(revokeNote(device("active", true), true)).toBe("local");
    expect(revokeNote(device("active", true), false)).toBe("local");
    expect(revokeNote(device("revoked", false), true)).toBe("revoked");
    expect(revokeNote(device("revoked", false), false)).toBe("revoked");
    // Only an active generation can be revoked, whoever asks.
    expect(revokeNote(device("inactive", false), true)).toBe("unavailable");
    expect(revokeNote(device("conflict", false), false)).toBe("unavailable");
    expect(revokeNote(device("active", false), false)).toBe("needs-admin");
  });

  it("offers a pending device for removal, through the same revocation", () => {
    const pending = device("pending", false);
    expect(revokeNote(pending, true)).toBe("remove");
    expect(canRevokeDevice(pending, true)).toBe(true);
    expect(revokeNote(pending, false)).toBe("needs-admin");
    // An active device signed its own activation: it revokes, never "removes".
    expect(revokeNote(device("active", false), true)).toBe("revoke");
  });

  it("matches revoke response by device id and generation together", () => {
    const response = revokeResponse();
    expect(
      revokeResponseMatchesTarget(response, {
        deviceId: "device",
        deviceGeneration: 4,
      }),
    ).toBe(true);
    expect(
      revokeResponseMatchesTarget(response, {
        deviceId: "device",
        deviceGeneration: 5,
      }),
    ).toBe(false);
  });

  it("keeps network degradation out of snapshot projection recovery", () => {
    expect(revokeProjectionDegraded(revokeResponse(), false)).toBe(false);
    expect(
      revokeProjectionDegraded(
        { ...revokeResponse(), networkRefreshFailed: true },
        false,
      ),
    ).toBe(false);
    expect(
      revokeProjectionDegraded(
        { ...revokeResponse(), viewRefreshDegraded: true },
        false,
      ),
    ).toBe(true);
    expect(
      revokeProjectionDegraded(
        { ...revokeResponse(), snapshotRefreshFailed: true },
        false,
      ),
    ).toBe(true);
    expect(revokeProjectionDegraded(revokeResponse(), true)).toBe(true);
  });
});

function device(
  status: DeviceSnapshot["status"],
  isLocal: boolean,
): DeviceSnapshot {
  return {
    deviceId: "device",
    deviceGeneration: 4,
    status,
    isLocal,
    irohEndpointId: null,
    name: null, platform: null, addedAtMs: null, lastActiveAtMs: null, unused: false, inactive: false,
  };
}

function revokeResponse(): DeviceRevokeResponse {
  return {
    revision: 9,
    snapshot: null,
    deviceId: "device",
    deviceGeneration: 4,
    manifestId: "manifest",
    frozenSeq: 7,
    viewRefreshDegraded: false,
    networkRefreshFailed: false,
    snapshotRefreshFailed: false,
  };
}
