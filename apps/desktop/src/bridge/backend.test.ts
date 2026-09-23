import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  acceptContact,
  blockContact,
  clearConversationHistory,
  commandErrorCode,
  commandErrorDiagnostic,
  createAccount,
  discardSpaceAttachmentSelection,
  getConversationPage,
  ignoreContact,
  markConversationRead,
  pickSpaceAttachments,
  removeSpaceAttachmentSelectionFile,
  resumeAccountBackup,
  resumeDevicePairing,
  cancelDevicePairing,
  type AccountBackupResponse,
  type ContactSnapshot,
  type ConversationPageResponse,
} from "./backend";

it("targets pairing resume and discard at the captured persistent session", async () => {
  vi.mocked(invoke).mockResolvedValue({});
  await resumeDevicePairing("session-a");
  expect(invoke).toHaveBeenLastCalledWith("resume_device_pairing", { sessionId: "session-a" });
  await cancelDevicePairing("session-b");
  expect(invoke).toHaveBeenLastCalledWith("cancel_device_pairing", { sessionId: "session-b" });
});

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
  ] as const)(
    "preserves backend verification positions for %s",
    async (command, call) => {
      const result = await call();

      expect(invoke).toHaveBeenCalledWith(command);
      expect(result.verificationPositions).toEqual([0, 4, 8]);
    },
  );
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

  it("retains only closed backend diagnostics", () => {
    expect(commandErrorDiagnostic({ diagnostic: "terminal_governance" })).toBe(
      "terminal_governance",
    );
    for (const diagnostic of [
      null,
      "",
      "TerminalGovernance",
      "raw path C:\\private",
      "x".repeat(129),
      { toString: () => "terminal_governance" },
    ]) expect(commandErrorDiagnostic({ diagnostic })).toBeNull();
  });

  it.each(["platform_vault_unavailable", "platform_vault_access_failed"])(
    "preserves the stable platform vault error code %s",
    (code) => {
      expect(commandErrorCode({ code })).toBe(code);
    },
  );
});

// The legacy room-protocol Space query/mutation commands this describe block
// used to cover (Space list/detail, channels, categories, invites, join
// requests/links, members/governance, messages) were removed from
// `backend.ts` in the S7b2e frontend cutover; only the protocol-agnostic
// attachment-selection picker survives (see that file's own doc comment).
describe("Space attachment selection bridge contract", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it("picks, removes, and discards exact opaque Space attachment selections", async () => {
    const selectionToken = `${"B".repeat(42)}A`;
    const selection = {
      selectionToken,
      files: [
        { fileName: "notes.txt", sizeBytes: "42" },
        { fileName: "other.txt", sizeBytes: "7" },
      ],
      expiresAtMs: "18446744073709551615",
      generation: 0,
    };
    const remaining = {
      ...selection,
      files: [{ fileName: "other.txt", sizeBytes: "7" }],
      generation: 1,
    };
    vi.mocked(invoke)
      .mockResolvedValueOnce(selection)
      .mockResolvedValueOnce({ selection: remaining })
      .mockResolvedValueOnce({ discarded: true });

    expect(await pickSpaceAttachments("space-id", "channel-id")).toEqual(
      selection,
    );
    expect(invoke).toHaveBeenNthCalledWith(1, "pick_space_attachments", {
      spaceId: "space-id",
      channelId: "channel-id",
    });
    expect(
      await removeSpaceAttachmentSelectionFile(
        "space-id",
        "channel-id",
        selection,
        0,
      ),
    ).toEqual({ selection: remaining });
    expect(invoke).toHaveBeenNthCalledWith(
      2,
      "remove_space_attachment_selection_file",
      {
        spaceId: "space-id",
        channelId: "channel-id",
        selectionToken,
        attachmentIndex: 0,
        expectedSelectionGeneration: 0,
      },
    );
    await discardSpaceAttachmentSelection(
      "space-id",
      "channel-id",
      selectionToken,
    );
    expect(invoke).toHaveBeenNthCalledWith(
      3,
      "discard_space_attachment_selection",
      {
        spaceId: "space-id",
        channelId: "channel-id",
        selectionToken,
      },
    );
  });

  it("accepts null after removing the last Space attachment selection file", async () => {
    const selectionToken = `${"B".repeat(42)}A`;
    const finalSelection = {
      selectionToken,
      files: [{ fileName: "only.txt", sizeBytes: "1" }],
      expiresAtMs: "5",
      generation: 4_294_967_295,
    };
    vi.mocked(invoke).mockResolvedValue({ selection: null });
    await expect(
      removeSpaceAttachmentSelectionFile(
        "space-id",
        "channel-id",
        finalSelection,
        0,
      ),
    ).resolves.toEqual({ selection: null });
    vi.mocked(invoke).mockResolvedValue({ selection: finalSelection });
    await expect(
      removeSpaceAttachmentSelectionFile("space-id", "channel-id", finalSelection, 0),
    ).rejects.toThrow(/final response/u);
  });

  it("accepts ContentFileName whitespace and exact 255-byte bound", async () => {
    const contentFileNameBytes = 255;
    const selection = {
      selectionToken: `${"B".repeat(42)}A`,
      files: [
        { fileName: " leading space.txt", sizeBytes: "1" },
        { fileName: "a".repeat(contentFileNameBytes), sizeBytes: "2" },
      ],
      expiresAtMs: "1",
      generation: 0,
    };
    vi.mocked(invoke).mockResolvedValue(selection);
    await expect(
      pickSpaceAttachments("space-id", "channel-id"),
    ).resolves.toEqual(selection);
  });

  it.each([
    ["extra selection key", { extra: true }],
    ["noncanonical token", { selectionToken: `${"B".repeat(42)}B` }],
    ["zero token", { selectionToken: "A".repeat(43) }],
    ["empty files", { files: [] }],
    [
      "too many files",
      { files: Array.from({ length: 9 }, () => ({ fileName: "a", sizeBytes: "1" })) },
    ],
    ["file extra key", { files: [{ fileName: "a", sizeBytes: "1", extra: true }] }],
    ["empty file name", { files: [{ fileName: "", sizeBytes: "1" }] }],
    ["oversized file name", { files: [{ fileName: "a".repeat(256), sizeBytes: "1" }] }],
    ["oversized UTF-8 file name", { files: [{ fileName: "é".repeat(128), sizeBytes: "1" }] }],
    ["noncanonical size", { files: [{ fileName: "a", sizeBytes: "01" }] }],
    ["oversized size", { files: [{ fileName: "a", sizeBytes: "18446744073709551616" }] }],
    ["noncanonical expiry", { expiresAtMs: "01" }],
    ["oversized expiry", { expiresAtMs: "18446744073709551616" }],
    ["negative generation", { generation: -1 }],
    ["fractional generation", { generation: 0.5 }],
    ["oversized generation", { generation: 4_294_967_296 }],
  ])("rejects hostile Space attachment selection response: %s", async (_label, change) => {
    const selection = {
      selectionToken: `${"B".repeat(42)}A`,
      files: [{ fileName: "notes.txt", sizeBytes: "42" }],
      expiresAtMs: "18446744073709551615",
      generation: 0,
      ...change,
    };
    vi.mocked(invoke).mockResolvedValue(selection);
    await expect(pickSpaceAttachments("space-id", "channel-id")).rejects.toThrow(
      /Space attachment selection/u,
    );
  });

  it.each([
    ["bad token", { selectionToken: "opaque-selection" }, 0],
    ["huge token", { selectionToken: "A".repeat(1_000_000) }, 0],
    ["noncanonical token", { selectionToken: `${"B".repeat(42)}B` }, 0],
    ["zero token", { selectionToken: "A".repeat(43) }, 0],
    ["negative index", {}, -1],
    ["oversized index", {}, 4_294_967_296],
    ["out of range index", {}, 2],
    ["negative generation", { generation: -1 }, 0],
    ["fractional generation", { generation: 0.5 }, 0],
    ["oversized generation", { generation: 4_294_967_296 }, 0],
    ["nonfinal max generation", { generation: 4_294_967_295 }, 0],
  ])(
    "rejects invalid remove-file request before invoke: %s",
    async (_label, selectionChange, index) => {
      const selection = {
        selectionToken: `${"B".repeat(42)}A`,
        files: [
          { fileName: "a", sizeBytes: "1" },
          { fileName: "b", sizeBytes: "2" },
        ],
        expiresAtMs: "3",
        generation: 0,
        ...selectionChange,
      };
      expect(() =>
        removeSpaceAttachmentSelectionFile(
          "space-id",
          "channel-id",
          selection,
          index,
        ),
      ).toThrow();
      expect(invoke).not.toHaveBeenCalled();
    },
  );

  it("rejects malformed and request-mismatched remove-file responses", async () => {
    const original = {
      selectionToken: `${"B".repeat(42)}A`,
      files: [
        { fileName: "a", sizeBytes: "1" },
        { fileName: "b", sizeBytes: "2" },
      ],
      expiresAtMs: "3",
      generation: 0,
    };
    const validNext = {
      selectionToken: original.selectionToken,
      files: [{ fileName: "b", sizeBytes: "2" }],
      expiresAtMs: "3",
      generation: 1,
    };
    for (const response of [
      [],
      { selection: null, extra: true },
      {},
      { selection: false },
      { selection: null },
      { selection: { ...validNext, selectionToken: `${"C".repeat(42)}A` } },
      { selection: { ...validNext, generation: 2 } },
      { selection: { ...validNext, expiresAtMs: "4" } },
      { selection: { ...validNext, files: original.files.slice(0, 1) } },
    ]) {
      vi.mocked(invoke).mockResolvedValue(response);
      await expect(
        removeSpaceAttachmentSelectionFile("space-id", "channel-id", original, 0),
      ).rejects.toThrow();
    }
  });

  it("copies the remove-file snapshot before invoke", async () => {
    const original = {
      selectionToken: `${"B".repeat(42)}A`,
      files: [
        { fileName: "a", sizeBytes: "1" },
        { fileName: "b", sizeBytes: "2" },
      ],
      expiresAtMs: "3",
      generation: 0,
    };
    let settle!: (value: unknown) => void;
    vi.mocked(invoke).mockImplementation(
      () => new Promise((resolve) => { settle = resolve; }),
    );
    const pending = removeSpaceAttachmentSelectionFile(
      "space-id",
      "channel-id",
      original,
      0,
    );
    original.files[1] = { fileName: "mutated", sizeBytes: "9" };
    original.generation = 9;
    settle({
      selection: {
        selectionToken: `${"B".repeat(42)}A`,
        files: [{ fileName: "b", sizeBytes: "2" }],
        expiresAtMs: "3",
        generation: 1,
      },
    });
    await expect(pending).resolves.toEqual({
      selection: {
        selectionToken: `${"B".repeat(42)}A`,
        files: [{ fileName: "b", sizeBytes: "2" }],
        expiresAtMs: "3",
        generation: 1,
      },
    });
  });
});
