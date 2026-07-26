import { describe, expect, it } from "vitest";

import type {
  DeviceRevokeResponse,
  DeviceSnapshot,
} from "../../bridge/backend";
import {
  canRevokeDevice,
  revokeCommittedDegraded,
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

  it("keeps every committed refresh failure degraded", () => {
    const fields = [
      "viewRefreshDegraded",
      "networkRefreshFailed",
      "snapshotRefreshFailed",
    ] as const;
    expect(revokeCommittedDegraded(revokeResponse(), false)).toBe(false);
    for (const field of fields) {
      expect(
        revokeCommittedDegraded(
          { ...revokeResponse(), [field]: true },
          false,
        ),
      ).toBe(true);
    }
    expect(revokeCommittedDegraded(revokeResponse(), true)).toBe(true);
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
