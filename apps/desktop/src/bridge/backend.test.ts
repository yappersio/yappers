import { snapshotFixture, packetFixture, friendFixture } from "./boundaryValidation.fixtures";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  acceptContact,
  blockContact,
  clearConversationHistory,
  commandErrorCode,
  confirmRestoreBackup,
  restoreBackupSearch,
  createAccount,
  discardSpaceAttachmentSelection,
  getConversationPage,
  getConversationPageAround,
  ignoreContact,
  markConversationRead,
  pickSpaceAttachments,
  profileAvatarMediaType,
  readProfileAvatar,
  removeFriend,
  removeSpaceAttachmentSelectionFile,
  resumeAccountBackup,
  resumeDevicePairing,
  cancelDevicePairing,
  sendDirectMessage,
  unblockContact,
  updateProfile,
  type AccountBackupResponse,
  type ContactSnapshot,
  type ConversationPageResponse,
} from "./backend";

const key = {
  owner: "1".repeat(64), version: "18446744073709551615",
  authorDeviceId: "2".repeat(64), authorGeneration: 7, ciphertextHash: "3".repeat(64),
};
const token = "4".repeat(64);

afterEach(() => { vi.mocked(invoke).mockReset(); });

it("sends the original review, fetch target and explicit apply as distinct restore actions", async () => {
  const action = { kind: "install", key, token } as const;
  const review = {
    kind: "confirm_install", action, version: key.version, foundAtMs: 123,
    holderName: null, holderAccount: null, newerKnown: null, preview: null,
  };
  const installed = {
    kind: "installed", key, version: key.version, contacts: 1, contactsWaiting: 0,
    contactsFailed: 0, spaces: 2, recordsLeft: 0, ciphertextHash: null,
    preferences: null, settingsSkipped: [], history: null,
  };
  const fetch = { kind: "fetch", target: "a".repeat(64) } as const;
  vi.mocked(invoke).mockResolvedValueOnce({ kind: "needs_unlock", action: fetch })
    .mockResolvedValueOnce(review).mockResolvedValueOnce(installed)
    .mockResolvedValueOnce({ ...installed, ciphertextHash: key.ciphertextHash })
    .mockResolvedValueOnce({ kind: "ended", installed: true });
  await expect(restoreBackupSearch()).resolves.toEqual({ kind: "needs_unlock", action: fetch });
  expect(invoke).toHaveBeenLastCalledWith("restore_backup_search");
  await expect(confirmRestoreBackup(fetch, "first")).resolves.toEqual(review);
  expect(invoke).toHaveBeenLastCalledWith("confirm_restore_backup", { action: fetch, rootPassword: "first" });
  await expect(confirmRestoreBackup(action, "second")).resolves.toEqual(installed);
  expect(invoke).toHaveBeenLastCalledWith("confirm_restore_backup", { action, rootPassword: "second" });
  const apply = { kind: "apply", key } as const;
  await expect(confirmRestoreBackup(apply)).resolves.toEqual({ ...installed, ciphertextHash: key.ciphertextHash });
  expect(invoke).toHaveBeenLastCalledWith("confirm_restore_backup", { action: apply, rootPassword: undefined });
  await confirmRestoreBackup({ kind: "retry" });
  expect(invoke).toHaveBeenLastCalledWith("confirm_restore_backup", { action: { kind: "retry" }, rootPassword: undefined });
});

it("rejects ambiguous restore actions before sending a password to native", async () => {
  vi.mocked(invoke).mockClear();
  for (const action of [true, { kind: "install", key }, { kind: "install", key, token: "no" },
    { kind: "apply", key, token }, { kind: "fetch", target: null }, { kind: "retry", install: true }]) {
    await expect(confirmRestoreBackup(action as never, "unused")).rejects.toMatchObject({ code: "bridge_validation_failed" });
  }
  expect(invoke).not.toHaveBeenCalled();
});

it("targets pairing resume and discard at the captured persistent session", async () => {
  vi.mocked(invoke).mockResolvedValue(response.snapshot);
  await resumeDevicePairing("session-a");
  expect(invoke).toHaveBeenLastCalledWith("resume_device_pairing", { sessionId: "session-a" });
  await cancelDevicePairing("session-b");
  expect(invoke).toHaveBeenLastCalledWith("cancel_device_pairing", { sessionId: "session-b" });
  await cancelDevicePairing("session-c", true);
  expect(invoke).toHaveBeenLastCalledWith("cancel_device_pairing", {
    sessionId: "session-c", confirmedInstalled: true,
  });
});

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const response: AccountBackupResponse = {
  snapshot: snapshotFixture,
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
    vi.mocked(invoke).mockResolvedValue(response.snapshot).mockResolvedValueOnce(friendFixture);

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
    await unblockContact("peer-id");
    expect(invoke).toHaveBeenLastCalledWith("unblock_contact", {
      peerAccountId: "peer-id",
    });
    await removeFriend("peer-id");
    expect(invoke).toHaveBeenLastCalledWith("remove_friend", {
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
        peerAccountId: "a".repeat(64),
        deliveryId: "b".repeat(32),
        packetId: "c".repeat(64),
        createdAtMs: 100,
        admittedAtMs: 101,
        archiveSeq: "18446744073709551614",
        pageCursor: "1", editedAtMs: null, unreadable: false, reactions: [],
        text: "hello",
        replyTo: {
          deliveryId: "d".repeat(32),
          state: "available",
          authorAccountId: "e".repeat(64),
          excerpt: "lunch?",
          mentionsReader: true,
          expression: null,
        },
        attachments: [],
        gif: null,
      },
    ],
    nextBeforeSeq: "9007199254740993",
    readThroughSeq: "9007199254740992", readThroughCreatedAtMs: null,
    locked: false,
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
    expect(newest.messages[0]?.replyTo?.deliveryId).toBe("d".repeat(32));
  });

  it("jumps to the page around a delivery (test round 1, T20)", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...conversationPage, hasNewer: true });

    const around = await getConversationPageAround("peer-id", "delivery-before");
    expect(invoke).toHaveBeenLastCalledWith("get_conversation_page_around", {
      peerAccountId: "peer-id",
      deliveryId: "delivery-before",
    });
    expect(around.hasNewer).toBe(true);
  });

  it("sends a direct message with or without a reply target (test round 1, T20)", async () => {
    vi.mocked(invoke).mockResolvedValue(packetFixture);

    await sendDirectMessage("peer-id", "plain");
    expect(invoke).toHaveBeenLastCalledWith("send_direct_message", {
      peerAccountId: "peer-id",
      text: "plain",
      replyTo: null,
    });
    await sendDirectMessage("peer-id", "coming", "delivery-before");
    expect(invoke).toHaveBeenLastCalledWith("send_direct_message", {
      peerAccountId: "peer-id",
      text: "coming",
      replyTo: "delivery-before",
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

describe("profile photo bridge contract", () => {
  const ACCOUNT_ID = "a".repeat(64);
  const png = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00];
  const webp = [0x52, 0x49, 0x46, 0x46, 0x04, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50];
  const jpeg = [0xff, 0xd8, 0xff, 0xe0];

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it("keeps, removes or sets the photo with a profile update", async () => {
    vi.mocked(invoke).mockResolvedValue(response.snapshot);
    const text = { displayName: "Ada", about: "notes", status: "", banner: null };

    await updateProfile("Ada", "notes", "");
    expect(invoke).toHaveBeenLastCalledWith("update_profile", { ...text, avatar: null });
    await updateProfile("Ada", "notes", "", { kind: "keep" });
    expect(invoke).toHaveBeenLastCalledWith("update_profile", { ...text, avatar: null });
    await updateProfile("Ada", "notes", "", { kind: "remove" });
    expect(invoke).toHaveBeenLastCalledWith("update_profile", {
      ...text,
      avatar: { kind: "remove" },
    });
    await updateProfile("Ada", "notes", "", { kind: "set", bytes: new Uint8Array(png) });
    expect(invoke).toHaveBeenLastCalledWith("update_profile", {
      ...text,
      avatar: { kind: "set", avatarBase64: "iVBORw0KGgoA" },
    });
  });

  it("keeps, removes or sets the banner with a profile update", async () => {
    vi.mocked(invoke).mockResolvedValue(response.snapshot);
    const text = { displayName: "Ada", about: "", status: "", avatar: null };

    await updateProfile("Ada", "", "", { kind: "keep" }, { kind: "remove" });
    expect(invoke).toHaveBeenLastCalledWith("update_profile", {
      ...text,
      banner: { kind: "remove" },
    });
    await updateProfile("Ada", "", "", { kind: "keep" }, { kind: "set", key: "city-rome" });
    expect(invoke).toHaveBeenLastCalledWith("update_profile", {
      ...text,
      banner: { kind: "set", key: "city-rome" },
    });
  });

  it("names a photo's type from its signature", () => {
    expect(profileAvatarMediaType(new Uint8Array(png))).toBe("image/png");
    expect(profileAvatarMediaType(new Uint8Array(webp))).toBe("image/webp");
    expect(profileAvatarMediaType(new Uint8Array(jpeg))).toBe("image/jpeg");
    expect(profileAvatarMediaType(new Uint8Array([0x47, 0x49, 0x46]))).toBeNull();
    expect(profileAvatarMediaType(new Uint8Array(webp.slice(0, 11)))).toBeNull();
  });

  it("reads a photo as raw bytes with its type, and none as null", async () => {
    for (const [bytes, mediaType] of [
      [png, "image/png"],
      [webp, "image/webp"],
      [jpeg, "image/jpeg"],
    ] as const) {
      const buffer = new Uint8Array(bytes).buffer;
      vi.mocked(invoke).mockResolvedValue(buffer);
      await expect(readProfileAvatar(ACCOUNT_ID)).resolves.toEqual({ bytes: buffer, mediaType });
      expect(invoke).toHaveBeenLastCalledWith("profile_avatar", { accountId: ACCOUNT_ID });
    }
    vi.mocked(invoke).mockResolvedValue(new ArrayBuffer(0));
    await expect(readProfileAvatar(ACCOUNT_ID)).resolves.toBeNull();
  });

  it.each([
    ["a JSON array", png],
    ["a typed-array view", new Uint8Array(png)],
    ["bytes of no photo type", new Uint8Array([1, 2, 3]).buffer],
  ])("rejects %s", async (_label, value) => {
    vi.mocked(invoke).mockResolvedValue(value);
    await expect(readProfileAvatar(ACCOUNT_ID)).rejects.toThrow("Profile avatar response");
  });

  it("refuses an account id that is none before invoking", async () => {
    await expect(readProfileAvatar("A".repeat(64))).rejects.toThrow("accountId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });
});
