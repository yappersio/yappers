import { parseDmAttachment } from "./dmAttachmentDto";
import { packetFixture } from "./boundaryValidation.fixtures";
import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  discardDmAttachmentSelection,
  dmCancelAttachmentFetch,
  dmExportAttachment,
  dmFetchAttachment,
  dmSendAttachments,
  dmSharedContent,
  pickDmAttachments,
  previewDmAttachment,
  removeDmAttachmentSelectionFile,
  scopedSharedContent,
  type DmAttachmentSelectionRef,
} from "./dmAttachmentsBridge";
import { commandErrorCode } from "./scopedValidation";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const PEER_ACCOUNT_ID = "1".repeat(64);
const DELIVERY_ID = "2".repeat(32);
const CONTENT_ID = "3".repeat(64);
const SPACE_ID = "4".repeat(64);
const CHANNEL_ID = "5".repeat(64);
const FETCH_CANCEL_ID = "7".repeat(32);
const OPERATION_ID = "6".repeat(64);
/** A canonical, 32-byte, non-all-zero base64url selection token, as `backend.test.ts` uses. */
const SELECTION_TOKEN = `${"B".repeat(42)}A`;

const validSelection: DmAttachmentSelectionRef = { selectionToken: SELECTION_TOKEN, generation: 0 };

const attachment = {
  contentId: CONTENT_ID,
  fileName: "photo.png",
  mediaType: "image/png",
  plaintextBytes: 20,
  state: "not_downloaded",
  failure: null,
  fetchCancelId: null,
  wait: null,
};

const selection = {
  selectionToken: SELECTION_TOKEN,
  files: [
    { fileName: "photo.png", sizeBytes: "20" },
    { fileName: "notes.txt", sizeBytes: "12" },
  ],
  expiresAtMs: "1800000000000",
  generation: 0,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("parseDmAttachment", () => {
  it("reads each state, with a failure code only when failed", () => {
    expect(parseDmAttachment(attachment)).toEqual(attachment);
    expect(
      parseDmAttachment({
        ...attachment,
        state: "failed",
        failure: "dm_attachment_sender_unreachable",
      }).failure,
    ).toBe("dm_attachment_sender_unreachable");
    expect(() => parseDmAttachment({ ...attachment, state: "failed" })).toThrow();
    expect(() =>
      parseDmAttachment({ ...attachment, failure: "dm_attachment_transfer_failed" }),
    ).toThrow();
    expect(() => parseDmAttachment({ ...attachment, state: "pending" })).toThrow();
    expect(() => parseDmAttachment({ ...attachment, extra: true })).toThrow();
  });

  it("reads how far a waiting file got, and only for a waiting one", () => {
    const wait = { receivedBytes: 40, retrying: true };
    const waiting = { ...attachment, state: "waiting", wait };
    expect(parseDmAttachment(waiting)).toEqual(waiting);
    expect(() => parseDmAttachment({ ...waiting, wait: null })).toThrow();
    expect(() => parseDmAttachment({ ...attachment, wait })).toThrow();
    for (const bad of [{ receivedBytes: 40 }, { ...wait, receivedBytes: -1 }, { ...wait, retrying: 1 }, { ...wait, extra: 1 }]) {
      expect(() => parseDmAttachment({ ...waiting, wait: bad })).toThrow();
    }
  });

  it("reads the id a running fetch can be cancelled by, and only a well-formed one", () => {
    const running = { ...attachment, state: "downloading", fetchCancelId: FETCH_CANCEL_ID };
    expect(parseDmAttachment(running).fetchCancelId).toBe(FETCH_CANCEL_ID);
    const { fetchCancelId: _missing, ...without } = running;
    expect(() => parseDmAttachment(without)).toThrow();
    for (const bad of ["", "7".repeat(31), "7".repeat(33), "g".repeat(32), "A".repeat(32), 7]) {
      expect(() => parseDmAttachment({ ...running, fetchCancelId: bad })).toThrow();
    }
  });
});

describe("the DM picker", () => {
  it("binds a pick to its conversation and reads the shared selection shape", async () => {
    vi.mocked(invoke).mockResolvedValue(selection);
    await expect(pickDmAttachments(PEER_ACCOUNT_ID)).resolves.toEqual(selection);
    expect(invoke).toHaveBeenCalledWith("pick_dm_attachments", {
      peerAccountId: PEER_ACCOUNT_ID,
    });

    vi.mocked(invoke).mockResolvedValue(null);
    await expect(pickDmAttachments(PEER_ACCOUNT_ID)).resolves.toBeNull();
    await expect(pickDmAttachments("bad")).rejects.toThrow("peerAccountId is invalid");
  });

  it("discards and removes files of a selection", async () => {
    vi.mocked(invoke).mockResolvedValue({ discarded: true });
    await expect(
      discardDmAttachmentSelection(PEER_ACCOUNT_ID, SELECTION_TOKEN),
    ).resolves.toEqual({ discarded: true });
    expect(invoke).toHaveBeenCalledWith("discard_dm_attachment_selection", {
      peerAccountId: PEER_ACCOUNT_ID,
      selectionToken: SELECTION_TOKEN,
    });

    const shorter = { ...selection, files: [selection.files[1]], generation: 1 };
    vi.mocked(invoke).mockResolvedValue({ selection: shorter });
    await expect(
      removeDmAttachmentSelectionFile(PEER_ACCOUNT_ID, selection, 0),
    ).resolves.toEqual({ selection: shorter });
    expect(invoke).toHaveBeenLastCalledWith("remove_dm_attachment_selection_file", {
      peerAccountId: PEER_ACCOUNT_ID,
      selectionToken: SELECTION_TOKEN,
      attachmentIndex: 0,
      expectedSelectionGeneration: 0,
    });
    await expect(
      removeDmAttachmentSelectionFile(PEER_ACCOUNT_ID, selection, 2),
    ).rejects.toThrow();
  });
});

describe("dmSendAttachments", () => {
  it("passes the caption, reply and selection through", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...packetFixture, deliveryId: DELIVERY_ID });
    await dmSendAttachments(PEER_ACCOUNT_ID, "look", validSelection, DELIVERY_ID);
    expect(invoke).toHaveBeenCalledWith("dm_send_attachments", {
      peerAccountId: PEER_ACCOUNT_ID,
      text: "look",
      replyTo: DELIVERY_ID,
      attachmentSelection: validSelection,
    });
  });

  it("passes a caption at both bounds", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...packetFixture, deliveryId: DELIVERY_ID });
    for (const text of ["t".repeat(4_000), "ş".repeat(4_000), "\u{1f600}".repeat(4_000)]) {
      await dmSendAttachments(PEER_ACCOUNT_ID, text, validSelection);
      expect(invoke).toHaveBeenLastCalledWith("dm_send_attachments", expect.objectContaining({ text }));
    }
  });

  it.each([
    ["a malformed peer", "bad", "look", validSelection, null],
    ["a malformed reply", PEER_ACCOUNT_ID, "look", validSelection, "bad"],
    ["a hostile token", PEER_ACCOUNT_ID, "look", { ...validSelection, selectionToken: "x" }, null],
    ["an oversized caption", PEER_ACCOUNT_ID, "t".repeat(16 * 1024 + 1), validSelection, null],
    ["a caption over 4,000 characters", PEER_ACCOUNT_ID, "t".repeat(4_001), validSelection, null],
    ["a caption over 16,384 bytes", PEER_ACCOUNT_ID, "\u{1f600}".repeat(4_097), validSelection, null],
  ])("refuses %s before invoking", async (_label, peer, text, ref, replyTo) => {
    await expect(dmSendAttachments(peer, text, ref, replyTo)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("a DM file", () => {
  const expectedMetadata = { fileName: "photo.png", mediaType: "image/png", plaintextBytes: 20 };
  it("requires a valid purpose and exact expected metadata before fetch IPC", async () => {
    await expect(dmFetchAttachment(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID, "background" as never, expectedMetadata)).rejects.toThrow();
    await expect(dmFetchAttachment(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID, "automatic", undefined as never)).rejects.toThrow();
    await expect(dmFetchAttachment(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID, "manual", { ...expectedMetadata, path: "private" } as typeof expectedMetadata)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
    vi.mocked(invoke).mockResolvedValue({ fetched: true, waiting: false });
    await dmFetchAttachment(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID, "automatic", expectedMetadata);
    expect(invoke).toHaveBeenCalledWith("dm_fetch_attachment", { peerAccountId: PEER_ACCOUNT_ID,
      deliveryId: DELIVERY_ID, contentId: CONTENT_ID, purpose: "automatic", expectedMetadata });
  });
  it("fetches, saves and previews by delivery and content id", async () => {
    vi.mocked(invoke).mockResolvedValue({ fetched: true, waiting: false });
    await expect(
      dmFetchAttachment(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID, "manual", expectedMetadata),
    ).resolves.toEqual({ fetched: true, waiting: false });
    expect(invoke).toHaveBeenCalledWith("dm_fetch_attachment", {
      peerAccountId: PEER_ACCOUNT_ID,
      deliveryId: DELIVERY_ID,
      contentId: CONTENT_ID,
      purpose: "manual", expectedMetadata,
    });

    vi.mocked(invoke).mockResolvedValue({ destination: "C:\\saved\\photo.png", fileBytes: 20 });
    await expect(
      dmExportAttachment(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID, { fileName: "photo.png", mediaType: "image/png", plaintextBytes: 20 }),
    ).resolves.toEqual({ destination: "C:\\saved\\photo.png", fileBytes: 20 });
    vi.mocked(invoke).mockResolvedValue(null);
    await expect(dmExportAttachment(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID, { fileName: "photo.png", mediaType: "image/png", plaintextBytes: 20 })).resolves.toBeNull();

    const bytes = new Uint8Array([1, 2, 3]).buffer;
    vi.mocked(invoke).mockResolvedValue(bytes);
    await expect(previewDmAttachment(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID)).resolves.toBe(
      bytes,
    );
    vi.mocked(invoke).mockResolvedValue([1, 2, 3]);
    await expect(
      previewDmAttachment(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID),
    ).rejects.toThrow();
  });
  it("exports only with an exact raw press-time descriptor and rejects missing intent before IPC", async () => {
    const expectedMetadata = { fileName: "notes\u061c.js", mediaType: "application/javascript", plaintextBytes: 12 };
    vi.mocked(invoke).mockResolvedValue({ destination: "C:\\saved\\notes.js", fileBytes: 12 });
    await dmExportAttachment(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID, expectedMetadata);
    expect(invoke).toHaveBeenCalledWith("dm_export_attachment", { peerAccountId: PEER_ACCOUNT_ID,
      deliveryId: DELIVERY_ID, contentId: CONTENT_ID, expectedMetadata });
    vi.mocked(invoke).mockClear();
    await expect(dmExportAttachment(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID, undefined as never)).rejects.toThrow();
    await expect(dmExportAttachment(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID, { ...expectedMetadata, path: "C:\\file" } as typeof expectedMetadata)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("cancels a running fetch by the id its snapshot carries", async () => {
    vi.mocked(invoke).mockResolvedValue(true);
    await expect(
      dmCancelAttachmentFetch(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID, FETCH_CANCEL_ID),
    ).resolves.toBe(true);
    expect(invoke).toHaveBeenCalledWith("dm_cancel_attachment_fetch", {
      peerAccountId: PEER_ACCOUNT_ID,
      deliveryId: DELIVERY_ID,
      contentId: CONTENT_ID,
      fetchCancelId: FETCH_CANCEL_ID,
    });
    vi.mocked(invoke).mockResolvedValue(false);
    await expect(
      dmCancelAttachmentFetch(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID, FETCH_CANCEL_ID),
    ).resolves.toBe(false);
  });

  it("refuses a malformed cancel before invoking and a malformed answer after", async () => {
    await expect(
      dmCancelAttachmentFetch(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID, "bad"),
    ).rejects.toThrow("fetchCancelId is invalid");
    await expect(
      dmCancelAttachmentFetch(PEER_ACCOUNT_ID, "bad", CONTENT_ID, FETCH_CANCEL_ID),
    ).rejects.toThrow("deliveryId is invalid");
    expect(invoke).not.toHaveBeenCalled();
    vi.mocked(invoke).mockResolvedValue({ cancelled: true });
    await expect(
      dmCancelAttachmentFetch(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID, FETCH_CANCEL_ID),
    ).rejects.toThrow();
  });

  it("refuses malformed ids before invoking and passes the backend code through", async () => {
    await expect(dmFetchAttachment(PEER_ACCOUNT_ID, "bad", CONTENT_ID, "manual", expectedMetadata)).rejects.toThrow(
      "deliveryId is invalid",
    );
    await expect(previewDmAttachment(PEER_ACCOUNT_ID, DELIVERY_ID, "bad")).rejects.toThrow(
      "contentId is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();

    vi.mocked(invoke).mockRejectedValue({ code: "dm_attachment_not_downloaded" });
    const refused = await previewDmAttachment(PEER_ACCOUNT_ID, DELIVERY_ID, CONTENT_ID).catch(
      (error: unknown) => error,
    );
    expect(commandErrorCode(refused)).toBe("dm_attachment_not_downloaded");
  });
});

describe("shared content", () => {
  it("pages a DM conversation's files and links", async () => {
    vi.mocked(invoke).mockResolvedValue({
      entries: [
        {
          deliveryId: DELIVERY_ID,
          direction: "incoming",
          createdAtMs: 5,
          item: { kind: "attachment", attachment },
        },
        {
          deliveryId: DELIVERY_ID,
          direction: "outgoing",
          createdAtMs: 4,
          item: { kind: "link", url: "https://a.example/x" },
        },
      ],
      nextBeforeSeq: "7",
    });
    const page = await dmSharedContent(PEER_ACCOUNT_ID, "files", "12", 2);
    expect(invoke).toHaveBeenCalledWith("dm_shared_content", {
      peerAccountId: PEER_ACCOUNT_ID,
      kind: "files",
      beforeSeq: "12",
      limit: 2,
    });
    expect(page.entries[0]?.item).toEqual({ kind: "attachment", attachment });
    expect(page.entries[1]?.item).toEqual({ kind: "link", url: "https://a.example/x" });
    expect(page.nextBeforeSeq).toBe("7");

    vi.mocked(invoke).mockResolvedValue({ entries: [], nextBeforeSeq: null });
    await expect(dmSharedContent(PEER_ACCOUNT_ID, "links")).resolves.toEqual({
      entries: [],
      nextBeforeSeq: null,
    });
    expect(invoke).toHaveBeenLastCalledWith("dm_shared_content", {
      peerAccountId: PEER_ACCOUNT_ID,
      kind: "links",
      beforeSeq: null,
      limit: 30,
    });
  });

  it("refuses a bad kind, cursor, limit or entry", async () => {
    await expect(dmSharedContent(PEER_ACCOUNT_ID, "pictures" as "media")).rejects.toThrow();
    await expect(dmSharedContent(PEER_ACCOUNT_ID, "media", "07")).rejects.toThrow();
    await expect(dmSharedContent(PEER_ACCOUNT_ID, "media", null, 0)).rejects.toThrow();
    await expect(dmSharedContent(PEER_ACCOUNT_ID, "media", null, 101)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();

    vi.mocked(invoke).mockResolvedValue({
      entries: [
        {
          deliveryId: DELIVERY_ID,
          direction: "incoming",
          createdAtMs: 5,
          item: { kind: "link", url: "javascript:alert(1)" },
        },
      ],
      nextBeforeSeq: null,
    });
    await expect(dmSharedContent(PEER_ACCOUNT_ID, "links")).rejects.toThrow();
  });

  it("pages a Space channel's media with the channel attachment shape", async () => {
    const channelAttachment = {
      originOperationId: OPERATION_ID,
      fileName: "photo.png",
      mediaType: "image/png",
      ciphertextBytes: 300,
      plaintextBytes: 20,
      state: "available",
      wait: null,
    };
    vi.mocked(invoke).mockResolvedValue({
      entries: [
        {
          createOperationId: OPERATION_ID,
          authorAccountId: PEER_ACCOUNT_ID,
          authorDisplayName: "Ada  Park",
          originAccountId: PEER_ACCOUNT_ID,
          createdAtMs: 9,
          item: { kind: "attachment", attachment: channelAttachment },
        },
      ],
      nextCursor: "ab".repeat(40),
    });
    const page = await scopedSharedContent(SPACE_ID, CHANNEL_ID, "media", null, 10);
    expect(invoke).toHaveBeenCalledWith("scoped_shared_content", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      kind: "media",
      before: null,
      limit: 10,
    });
    expect(page.entries[0]?.item).toEqual({ kind: "attachment", attachment: channelAttachment });
    expect(page.entries[0]?.authorDisplayName).toBe("Ada  Park");
    expect(page.entries[0]?.originAccountId).toBe(PEER_ACCOUNT_ID);
    expect(page.nextCursor).toBe("ab".repeat(40));
    await expect(scopedSharedContent("bad", CHANNEL_ID, "media")).rejects.toThrow();
  });
});
