import { describe, expect, it } from "vitest";

import type {
  AccountBackupResponse,
  AppSnapshot,
} from "../../../bridge/backend";
import {
  backupCompletionSettled,
  canInstallBackupSession,
  clearBackupSession,
  offersCreateSessionProfile,
  retainsBackupSession,
  takeBackupSession,
} from "./backupSession";

describe("backup secret session", () => {
  it("takes backend positions and erases the response carrier", () => {
    const response = backupResponse([1, 5, 9]);
    const result = takeBackupSession(response, "create");

    expect(response.backupWords).toBe("");
    expect(result.kind).toBe("ready");
    if (result.kind === "ready") {
      expect(result.session.verificationPositions).toEqual([1, 5, 9]);
      expect(result.session.accountId).toBe("account-id");
      expect(result.session.origin).toBe("create");
    }
  });

  it.each([
    [[1, 1, 9], "duplicate"],
    [[-1, 5, 9], "negative"],
    [[1, 5, 12], "out of range"],
    [[1.5, 5, 9], "fractional"],
  ] as const)("rejects %s verification positions (%s)", (positions, _label) => {
    const response = backupResponse([
      positions[0],
      positions[1],
      positions[2],
    ]);

    expect(takeBackupSession(response, "resume")).toEqual({
      kind: "invalid",
      code: "backup_response_invalid",
    });
    expect(response.backupWords).toBe("");
  });

  it("retains a session only for the matching canonical pending account", () => {
    const response = backupResponse([1, 5, 9]);
    const result = takeBackupSession(response, "resume");
    if (result.kind !== "ready") throw new Error("fixture must be valid");

    expect(
      retainsBackupSession(result.session, {
        kind: "ready",
        snapshot: response.snapshot,
      }),
    ).toBe(true);

    const settled = structuredClone(response.snapshot);
    if (settled.account.state !== "ready") {
      throw new Error("fixture must be ready");
    }
    settled.account.backupPending = false;
    expect(
      retainsBackupSession(result.session, {
        kind: "ready",
        snapshot: settled,
      }),
    ).toBe(false);

    const replaced = structuredClone(response.snapshot);
    if (replaced.account.state !== "ready") {
      throw new Error("fixture must be ready");
    }
    replaced.account.accountId = "replacement-account";
    expect(
      retainsBackupSession(result.session, {
        kind: "ready",
        snapshot: replaced,
      }),
    ).toBe(false);
  });

  it("rejects stale and unmounted response sessions", () => {
    const response = backupResponse([1, 5, 9]);
    const result = takeBackupSession(response, "create");
    if (result.kind !== "ready") throw new Error("fixture must be valid");
    const state = { kind: "ready", snapshot: response.snapshot } as const;

    expect(canInstallBackupSession(result.session, state, 4, 4, true)).toBe(
      true,
    );
    expect(canInstallBackupSession(result.session, state, 3, 4, true)).toBe(
      false,
    );
    expect(canInstallBackupSession(result.session, state, 4, 4, false)).toBe(
      false,
    );
  });

  it("offers profile only for the still-mounted create session", () => {
    const created = takeBackupSession(backupResponse([1, 5, 9]), "create");
    const resumed = takeBackupSession(backupResponse([1, 5, 9]), "resume");
    if (created.kind !== "ready" || resumed.kind !== "ready") {
      throw new Error("fixtures must be valid");
    }

    expect(offersCreateSessionProfile(created.session)).toBe(true);
    expect(offersCreateSessionProfile(resumed.session)).toBe(false);
  });

  it.each([
    "success",
    "abandon",
    "stale result",
    "route change",
    "unmount",
    "flow replacement",
  ])("erases words on %s", () => {
    const response = backupResponse([1, 5, 9]);
    const result = takeBackupSession(response, "create");
    if (result.kind !== "ready") throw new Error("fixture must be valid");

    expect(clearBackupSession(result.session)).toBeNull();
    expect(result.session.words).toBe("");
  });

  it("settles only from a real ready snapshot with backup closed", () => {
    const pending = backupResponse([1, 5, 9]).snapshot;
    expect(backupCompletionSettled(pending)).toBe(false);

    const ready = structuredClone(pending);
    if (ready.account.state !== "ready") {
      throw new Error("fixture must be ready");
    }
    ready.account.backupPending = false;
    expect(backupCompletionSettled(ready)).toBe(true);

    ready.account = {
      state: "recovery_required",
      accountId: "account-id",
      deviceId: "device-id",
      deviceGeneration: 1,
      backupPending: false,
    };
    expect(backupCompletionSettled(ready)).toBe(false);
  });
});

function backupResponse(
  verificationPositions: [number, number, number],
): AccountBackupResponse {
  return {
    snapshot: pendingSnapshot(),
    verificationPositions,
    backupWords:
      "sample-01 sample-02 sample-03 sample-04 sample-05 sample-06 sample-07 sample-08 sample-09 sample-10 sample-11 sample-12",
  };
}

function pendingSnapshot(): AppSnapshot {
  return {
    revision: 2,
    backend: {
      storeOpen: true,
      schemaVersion: 1,
      supportedSchemaVersion: 1,
      prereleaseDataArchived: false,
      contentStorageDegraded: false,
      network: { state: "waiting_for_account" },
      mailbox: { state: "ready" },
    },
    account: {
      state: "ready",
      accountId: "account-id",
      deviceId: "device-id",
      deviceGeneration: 1,
      profile: null,
      friendInvite: null,
      contacts: [],
      devices: { manifestId: "manifest-id", items: [] },
      isAdmin: true,
      backupPending: true,
    },
  };
}
