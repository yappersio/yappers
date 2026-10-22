import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  previewScopedAttachment,
  scopedCancelAttachmentWait,
  scopedExportAttachment,
  scopedFetchAttachment,
  scopedSendAttachments,
  type ScopedAttachmentSelectionRef,
} from "./scopedAttachmentsBridge";
import { commandErrorCode } from "./scopedValidation";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const CREATE_OPERATION_ID = "3".repeat(64);
const ORIGIN_OPERATION_ID = "4".repeat(64);
const MESSAGE_ID = "5".repeat(64);
const CONTENT_ID = "6".repeat(64);
const CIPHERTEXT_BLOB_HASH = "7".repeat(64);
const PROVIDER_ACCOUNT_ID = "8".repeat(64);

/** The same canonical, 32-byte, non-all-zero base64url fixture `backend.test.ts` already trusts for a legacy selection token -- the scoped registry generates tokens the identical way. */
const SELECTION_TOKEN = `${"B".repeat(42)}A`;

const validSelection: ScopedAttachmentSelectionRef = {
  selectionToken: SELECTION_TOKEN,
  generation: 0,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("scopedSendAttachments", () => {
  it("pre-validates spaceId/channelId before invoking", async () => {
    await expect(
      scopedSendAttachments("bad", CHANNEL_ID, "caption", validSelection),
    ).rejects.toThrow("spaceId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it.each([
    ["non-canonical token", { selectionToken: `${"B".repeat(42)}B`, generation: 0 }],
    ["opaque (not base64url-shaped) token", { selectionToken: "opaque-token", generation: 0 }],
    ["negative generation", { selectionToken: SELECTION_TOKEN, generation: -1 }],
    ["fractional generation", { selectionToken: SELECTION_TOKEN, generation: 0.5 }],
    ["oversized generation", { selectionToken: SELECTION_TOKEN, generation: 4_294_967_296 }],
  ])("pre-validates a hostile selection ref before invoking: %s", async (_label, selection) => {
    await expect(
      scopedSendAttachments(SPACE_ID, CHANNEL_ID, "caption", selection),
    ).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("passes text and the selection through and returns the sent ids", async () => {
    vi.mocked(invoke).mockResolvedValue({ messageId: MESSAGE_ID, operationId: CREATE_OPERATION_ID });
    const response = await scopedSendAttachments(SPACE_ID, CHANNEL_ID, "caption", validSelection);
    expect(invoke).toHaveBeenCalledWith("scoped_send_attachments", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      text: "caption",
      replyTo: null,
      attachmentSelection: validSelection,
    });
    expect(response).toEqual({ messageId: MESSAGE_ID, operationId: CREATE_OPERATION_ID });
  });

  it("passes a reply target through and pre-validates it (test round 1, T20)", async () => {
    await expect(
      scopedSendAttachments(SPACE_ID, CHANNEL_ID, "caption", validSelection, "bad"),
    ).rejects.toThrow("replyTo is invalid");
    expect(invoke).not.toHaveBeenCalled();

    vi.mocked(invoke).mockResolvedValue({ messageId: MESSAGE_ID, operationId: CREATE_OPERATION_ID });
    await scopedSendAttachments(SPACE_ID, CHANNEL_ID, null, validSelection, CREATE_OPERATION_ID);
    expect(invoke).toHaveBeenCalledWith(
      "scoped_send_attachments",
      expect.objectContaining({ replyTo: CREATE_OPERATION_ID }),
    );
  });

  it("passes the picked mentions through like a text send, and only when there are some (FE-03)", async () => {
    const mentioned = "9".repeat(64);
    vi.mocked(invoke).mockResolvedValue({ messageId: MESSAGE_ID, operationId: CREATE_OPERATION_ID });
    await scopedSendAttachments(SPACE_ID, CHANNEL_ID, "hi @someone", validSelection, null, [mentioned]);
    expect(invoke).toHaveBeenCalledWith("scoped_send_attachments", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      text: "hi @someone",
      replyTo: null,
      attachmentSelection: validSelection,
      mentions: [mentioned],
    });

    vi.mocked(invoke).mockClear();
    await scopedSendAttachments(SPACE_ID, CHANNEL_ID, "caption", validSelection, null, []);
    expect(invoke).toHaveBeenCalledWith(
      "scoped_send_attachments",
      expect.not.objectContaining({ mentions: expect.anything() }),
    );
  });

  it.each([
    ["an invalid account id", ["bad"]],
    ["more than eight accounts", Array.from({ length: 9 }, () => "9".repeat(64))],
  ])("pre-validates the mentions before invoking: %s", async (_label, mentions) => {
    await expect(
      scopedSendAttachments(SPACE_ID, CHANNEL_ID, "caption", validSelection, null, mentions),
    ).rejects.toThrow("mentions is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("allows a null caption (attachments with no text)", async () => {
    vi.mocked(invoke).mockResolvedValue({ messageId: MESSAGE_ID, operationId: CREATE_OPERATION_ID });
    await scopedSendAttachments(SPACE_ID, CHANNEL_ID, null, validSelection);
    expect(invoke).toHaveBeenCalledWith(
      "scoped_send_attachments",
      expect.objectContaining({ text: null }),
    );
  });
});

describe("scopedFetchAttachment", () => {
  const expectedMetadata = { fileName: "image.png", mediaType: "image/png", plaintextBytes: 4096 };
  it("requires fetch purpose and a frozen raw descriptor before native IPC", async () => {
    await expect(scopedFetchAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID,
      "background" as never, expectedMetadata)).rejects.toThrow();
    await expect(scopedFetchAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID,
      "automatic", undefined as never)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
    vi.mocked(invoke).mockResolvedValue({ fetched: true, waiting: false, contentId: null, ciphertextBlobHash: null,
      ciphertextBytes: null, providerAccountId: null });
    const raw = { ...expectedMetadata, fileName: "photo\u061c.png", mediaType: "IMAGE/PNG" };
    const fetching = scopedFetchAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, "automatic", raw);
    raw.fileName = "edited";
    await fetching;
    expect(invoke).toHaveBeenCalledWith("scoped_fetch_attachment", { spaceId: SPACE_ID, channelId: CHANNEL_ID,
      createOperationId: CREATE_OPERATION_ID, originOperationId: ORIGIN_OPERATION_ID, purpose: "automatic",
      expectedMetadata: { fileName: "photo\u061c.png", mediaType: "IMAGE/PNG", plaintextBytes: 4096 } });
  });
  it("returns every field on a freshly resolved fetch", async () => {
    vi.mocked(invoke).mockResolvedValue({
      fetched: true,
      waiting: false,
      contentId: CONTENT_ID,
      ciphertextBlobHash: CIPHERTEXT_BLOB_HASH,
      ciphertextBytes: 4_096,
      providerAccountId: PROVIDER_ACCOUNT_ID,
    });
    const response = await scopedFetchAttachment(
      SPACE_ID,
      CHANNEL_ID,
      CREATE_OPERATION_ID,
      ORIGIN_OPERATION_ID,
      "manual",
      expectedMetadata,
    );
    expect(invoke).toHaveBeenCalledWith("scoped_fetch_attachment", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      createOperationId: CREATE_OPERATION_ID,
      originOperationId: ORIGIN_OPERATION_ID,
      purpose: "manual", expectedMetadata,
    });
    expect(response.ciphertextBytes).toBe(4_096);
  });

  it("returns every optional field as null when the fetch folded into 'already available'", async () => {
    vi.mocked(invoke).mockResolvedValue({
      fetched: true,
      waiting: false,
      contentId: null,
      ciphertextBlobHash: null,
      ciphertextBytes: null,
      providerAccountId: null,
    });
    const response = await scopedFetchAttachment(
      SPACE_ID,
      CHANNEL_ID,
      CREATE_OPERATION_ID,
      ORIGIN_OPERATION_ID,
      "manual",
      expectedMetadata,
    );
    expect(response).toEqual({
      fetched: true,
      waiting: false,
      contentId: null,
      ciphertextBlobHash: null,
      ciphertextBytes: null,
      providerAccountId: null,
    });
  });

  it.each([
    ["negative ciphertextBytes", { ciphertextBytes: -1 }],
    ["bad contentId", { contentId: "short" }],
    ["bad providerAccountId", { providerAccountId: "short" }],
    ["non-boolean waiting", { waiting: "yes" }],
  ])("rejects: %s", async (_label, change) => {
    vi.mocked(invoke).mockResolvedValue({
      fetched: true,
      waiting: false,
      contentId: CONTENT_ID,
      ciphertextBlobHash: CIPHERTEXT_BLOB_HASH,
      ciphertextBytes: 1,
      providerAccountId: PROVIDER_ACCOUNT_ID,
      ...change,
    });
    await expect(
      scopedFetchAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, "manual", expectedMetadata),
    ).rejects.toThrow();
  });
});

describe("scopedCancelAttachmentWait", () => {
  it("names the file by its Space, channel and origin and returns whether it waited", async () => {
    vi.mocked(invoke).mockResolvedValue({ cancelled: true });
    await expect(scopedCancelAttachmentWait(SPACE_ID, CHANNEL_ID, ORIGIN_OPERATION_ID)).resolves.toBe(true);
    expect(invoke).toHaveBeenCalledWith("scoped_cancel_attachment_wait", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      originOperationId: ORIGIN_OPERATION_ID,
    });
  });

  it("refuses a bad id before native IPC and an unexpected answer after it", async () => {
    await expect(scopedCancelAttachmentWait("short", CHANNEL_ID, ORIGIN_OPERATION_ID)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
    vi.mocked(invoke).mockResolvedValue({ cancelled: true, extra: 1 });
    await expect(scopedCancelAttachmentWait(SPACE_ID, CHANNEL_ID, ORIGIN_OPERATION_ID)).rejects.toThrow();
  });
});

describe("scopedExportAttachment", () => {
  const expectedMetadata = { fileName: "note.txt", mediaType: "text/plain", plaintextBytes: 42 };
  it("forwards raw expected metadata and rejects a missing intent before invoking the picker", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await scopedExportAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, expectedMetadata);
    expect(invoke).toHaveBeenCalledWith("scoped_export_attachment", { spaceId: SPACE_ID, channelId: CHANNEL_ID,
      createOperationId: CREATE_OPERATION_ID, originOperationId: ORIGIN_OPERATION_ID, expectedMetadata });
    vi.mocked(invoke).mockClear();
    await expect(scopedExportAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, undefined as never)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
  it("returns the destination and byte count on a completed export", async () => {
    vi.mocked(invoke).mockResolvedValue({ destination: "C:\\exports\\note.txt", fileBytes: 42 });
    const response = await scopedExportAttachment(
      SPACE_ID,
      CHANNEL_ID,
      CREATE_OPERATION_ID,
      ORIGIN_OPERATION_ID,
      expectedMetadata,
    );
    expect(invoke).toHaveBeenCalledWith("scoped_export_attachment", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      createOperationId: CREATE_OPERATION_ID,
      originOperationId: ORIGIN_OPERATION_ID,
      expectedMetadata,
    });
    expect(response).toEqual({ destination: "C:\\exports\\note.txt", fileBytes: 42 });
  });

  it("returns null when the user cancelled the folder picker", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    const response = await scopedExportAttachment(
      SPACE_ID,
      CHANNEL_ID,
      CREATE_OPERATION_ID,
      ORIGIN_OPERATION_ID,
      expectedMetadata,
    );
    expect(response).toBeNull();
  });

  it("rejects an empty destination or a missing fileBytes", async () => {
    vi.mocked(invoke).mockResolvedValue({ destination: "", fileBytes: 1 });
    await expect(
      scopedExportAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, expectedMetadata),
    ).rejects.toThrow();
  });
});

describe("previewScopedAttachment", () => {
  it.each([
    ["spaceId", "bad", CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID],
    ["channelId", SPACE_ID, "bad", CREATE_OPERATION_ID, ORIGIN_OPERATION_ID],
    ["createOperationId", SPACE_ID, CHANNEL_ID, "bad", ORIGIN_OPERATION_ID],
    ["originOperationId", SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, "bad"],
  ])(
    "pre-validates %s before invoking",
    async (field, spaceId, channelId, createOperationId, originOperationId) => {
      await expect(
        previewScopedAttachment(spaceId, channelId, createOperationId, originOperationId),
      ).rejects.toThrow(`${field} is invalid`);
      expect(invoke).not.toHaveBeenCalled();
    },
  );

  it("invokes scoped_preview_attachment with the four ids and resolves the raw bytes", async () => {
    const bytes = new Uint8Array([0, 1, 2, 250, 255]).buffer;
    vi.mocked(invoke).mockResolvedValue(bytes);
    const response = await previewScopedAttachment(
      SPACE_ID,
      CHANNEL_ID,
      CREATE_OPERATION_ID,
      ORIGIN_OPERATION_ID,
    );
    expect(invoke).toHaveBeenCalledWith("scoped_preview_attachment", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      createOperationId: CREATE_OPERATION_ID,
      originOperationId: ORIGIN_OPERATION_ID,
    });
    expect(response).toBe(bytes);
    expect(Array.from(new Uint8Array(response))).toEqual([0, 1, 2, 250, 255]);
  });

  it("resolves an empty buffer as it is", async () => {
    vi.mocked(invoke).mockResolvedValue(new ArrayBuffer(0));
    const response = await previewScopedAttachment(
      SPACE_ID,
      CHANNEL_ID,
      CREATE_OPERATION_ID,
      ORIGIN_OPERATION_ID,
    );
    expect(response.byteLength).toBe(0);
  });

  it.each([
    ["a JSON array of numbers", [1, 2, 3]],
    ["a typed-array view", new Uint8Array([1, 2, 3])],
    ["a base64 string", "AQID"],
    ["null", null],
    ["a JSON object", { bytes: "AQID" }],
  ])("rejects a response that is not an ArrayBuffer: %s", async (_label, value) => {
    vi.mocked(invoke).mockResolvedValue(value);
    await expect(
      previewScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID),
    ).rejects.toThrow("Scoped preview attachment response is invalid");
  });

  it.each([
    ["not downloaded yet", "scoped_attachment_not_downloaded"],
    ["over the preview cap", "scoped_attachment_preview_too_large"],
    ["a message that no longer shows the attachment", "scoped_rejected"],
    ["an unknown attachment", "scoped_not_found"],
  ])("passes the backend's refusal through untouched: %s", async (_label, code) => {
    vi.mocked(invoke).mockRejectedValue({ code });
    const refusal = await previewScopedAttachment(
      SPACE_ID,
      CHANNEL_ID,
      CREATE_OPERATION_ID,
      ORIGIN_OPERATION_ID,
    ).catch((error: unknown) => error);
    expect(refusal).toEqual({ code });
    expect(commandErrorCode(refusal)).toBe(code);
  });
});
