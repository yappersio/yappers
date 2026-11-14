import { describe, expect, it } from "vitest";

import type { SalvageStatus } from "../../bridge/salvageBridge";
import { recoveryOfferAction } from "./SalvageFlow";

function status(overrides: Partial<SalvageStatus> = {}): SalvageStatus {
  return {
    state: "scanned",
    source: "C:\\data\\hub-old",
    accountId: "a".repeat(64),
    oldDeviceId: "b".repeat(64),
    oldDeviceGeneration: 1,
    rootReadable: true,
    rootNeedsPassword: false,
    deviceReadable: true,
    categories: [],
    error: null,
    reminderAtMs: null,
    updatedAtMs: 1,
    ...overrides,
  };
}

describe("the pending recovery offer", () => {
  it("waits while the app has not loaded an account state yet", () => {
    expect(recoveryOfferAction(null, null)).toBe("wait");
  });

  it("offers again on every uninitialized start until the job ends", () => {
    for (const state of ["available", "scanned", "importing", "failed", "cancelled"] as const) {
      expect(recoveryOfferAction("uninitialized", status({ state })), state).toBe("offer");
    }
  });

  it("clears the mark once the account exists", () => {
    expect(recoveryOfferAction("ready", status())).toBe("clear");
    expect(recoveryOfferAction("recovery_required", status())).toBe("clear");
  });

  it("clears the mark when the job is completed, skipped or has no source", () => {
    expect(recoveryOfferAction("uninitialized", status({ state: "completed" }))).toBe("clear");
    expect(recoveryOfferAction("uninitialized", status({ state: "skipped" }))).toBe("clear");
    expect(recoveryOfferAction("uninitialized", status({ state: "unavailable" }))).toBe("clear");
    expect(recoveryOfferAction("uninitialized", status({ source: null }))).toBe("clear");
  });
});
