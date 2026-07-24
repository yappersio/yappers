import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  acceptContact,
  blockContact,
  createAccount,
  ignoreContact,
  resumeAccountBackup,
  type AccountBackupResponse,
  type ContactSnapshot,
} from "./backend";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const response: AccountBackupResponse = {
  snapshot: {
    revision: 7,
    backend: {
      storeOpen: true,
      schemaVersion: 1,
      supportedSchemaVersion: 1,
      prereleaseDataArchived: false,
      contentStorageDegraded: false,
      network: { state: "waiting_for_account" },
    },
    account: {
      state: "ready",
      accountId: "account-id",
      deviceId: "device-id",
      deviceGeneration: 1,
      profile: null,
      friendCode: null,
      contacts: [],
      devices: { manifestId: "manifest-id", items: [] },
      isAdmin: true,
      backupPending: true,
    },
  },
  verificationPositions: [0, 4, 8],
  backupWords: "placeholder words stay inside mocked response",
};

describe("account backup bridge contract", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(response);
  });

  it.each([
    ["create_account", createAccount],
    ["resume_account_backup", resumeAccountBackup],
  ] as const)("preserves backend verification positions for %s", async (command, call) => {
    const result = await call();

    expect(invoke).toHaveBeenCalledWith(command);
    expect(result.verificationPositions).toEqual([0, 4, 8]);
  });
});

describe("desktop bridge contact contract", () => {
  it("matches the Tauri camelCase action eligibility projection", () => {
    const contact = {
      accountId: "peer",
      state: "pending",
      requestId: "request",
      profile: null,
      canAccept: true,
      canIgnore: true,
      canBlock: true,
    } satisfies ContactSnapshot;
    expect(Object.keys(contact)).toEqual([
      "accountId",
      "state",
      "requestId",
      "profile",
      "canAccept",
      "canIgnore",
      "canBlock",
    ]);
  });

  it("uses the registered relationship commands and exact identifiers", async () => {
    vi.mocked(invoke).mockResolvedValue(response.snapshot);

    await acceptContact("request-id");
    expect(invoke).toHaveBeenLastCalledWith("accept_contact", {
      requestId: "request-id",
    });
    await ignoreContact("peer-id", "request-id");
    expect(invoke).toHaveBeenLastCalledWith("ignore_contact", {
      peerAccountId: "peer-id",
      requestId: "request-id",
    });
    await blockContact("peer-id");
    expect(invoke).toHaveBeenLastCalledWith("block_contact", {
      peerAccountId: "peer-id",
    });
  });
});
