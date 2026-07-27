import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  acceptContact,
  blockContact,
  clearConversationHistory,
  commandErrorCode,
  createAccount,
  getConversationPage,
  ignoreContact,
  markConversationRead,
  resumeAccountBackup,
  type AccountBackupResponse,
  type ContactSnapshot,
  type ConversationPageResponse,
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

describe("conversation history bridge contract", () => {
  const conversationPage = {
    revision: 12,
    messages: [
      {
        direction: "incoming",
        peerAccountId: "peer-id",
        deliveryId: "delivery-id",
        packetId: "packet-id",
        createdAtMs: 100,
        admittedAtMs: 101,
        archiveSeq: "18446744073709551614",
        text: "hello",
      },
    ],
    nextBeforeSeq: "9007199254740993",
    readThroughSeq: "9007199254740992",
  } satisfies ConversationPageResponse;

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it("passes nullable and older-page cursors using exact registered arguments", async () => {
    vi.mocked(invoke).mockResolvedValue(conversationPage);

    const newest = await getConversationPage("peer-id", null);
    expect(invoke).toHaveBeenLastCalledWith("get_conversation_page", {
      peerAccountId: "peer-id",
      beforeSeq: null,
    });
    expect(newest.nextBeforeSeq).toBe("9007199254740993");
    expect(newest.messages[0]?.archiveSeq).toBe("18446744073709551614");

    await getConversationPage("peer-id", newest.nextBeforeSeq);
    expect(invoke).toHaveBeenLastCalledWith("get_conversation_page", {
      peerAccountId: "peer-id",
      beforeSeq: "9007199254740993",
    });
  });

  it("keeps read-through archive sequences as decimal strings", async () => {
    vi.mocked(invoke).mockResolvedValue({
      revision: 13,
      readThroughSeq: "18446744073709551615",
    });

    const result = await markConversationRead(
      "peer-id",
      "18446744073709551614",
    );

    expect(invoke).toHaveBeenLastCalledWith("mark_conversation_read", {
      peerAccountId: "peer-id",
      archiveSeq: "18446744073709551614",
    });
    expect(result.readThroughSeq).toBe("18446744073709551615");
  });

  it("binds local clear to only the peer account id", async () => {
    vi.mocked(invoke).mockResolvedValue({ revision: 14, removed: 2 });

    expect(await clearConversationHistory("peer-id")).toEqual({
      revision: 14,
      removed: 2,
    });
    expect(invoke).toHaveBeenLastCalledWith("clear_conversation_history", {
      peerAccountId: "peer-id",
    });
  });

  it("preserves the stable message history error code", () => {
    expect(commandErrorCode({ code: "message_history_failed" })).toBe(
      "message_history_failed",
    );
  });
});
