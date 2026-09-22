import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedExportAttachment,
  scopedFetchAttachment,
  scopedSendAttachments,
  type ScopedAttachmentSelectionRef,
} from "./scopedAttachmentsBridge";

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
      attachmentSelection: validSelection,
    });
    expect(response).toEqual({ messageId: MESSAGE_ID, operationId: CREATE_OPERATION_ID });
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
  it("returns every field on a freshly resolved fetch", async () => {
    vi.mocked(invoke).mockResolvedValue({
      fetched: true,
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
    );
    expect(invoke).toHaveBeenCalledWith("scoped_fetch_attachment", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      createOperationId: CREATE_OPERATION_ID,
      originOperationId: ORIGIN_OPERATION_ID,
    });
    expect(response.ciphertextBytes).toBe(4_096);
  });

  it("returns every optional field as null when the fetch folded into 'already available'", async () => {
    vi.mocked(invoke).mockResolvedValue({
      fetched: true,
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
    );
    expect(response).toEqual({
      fetched: true,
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
  ])("rejects: %s", async (_label, change) => {
    vi.mocked(invoke).mockResolvedValue({
      fetched: true,
      contentId: CONTENT_ID,
      ciphertextBlobHash: CIPHERTEXT_BLOB_HASH,
      ciphertextBytes: 1,
      providerAccountId: PROVIDER_ACCOUNT_ID,
      ...change,
    });
    await expect(
      scopedFetchAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID),
    ).rejects.toThrow();
  });
});

describe("scopedExportAttachment", () => {
  it("returns the destination and byte count on a completed export", async () => {
    vi.mocked(invoke).mockResolvedValue({ destination: "C:\\exports\\note.txt", fileBytes: 42 });
    const response = await scopedExportAttachment(
      SPACE_ID,
      CHANNEL_ID,
      CREATE_OPERATION_ID,
      ORIGIN_OPERATION_ID,
    );
    expect(invoke).toHaveBeenCalledWith("scoped_export_attachment", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      createOperationId: CREATE_OPERATION_ID,
      originOperationId: ORIGIN_OPERATION_ID,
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
    );
    expect(response).toBeNull();
  });

  it("rejects an empty destination or a missing fileBytes", async () => {
    vi.mocked(invoke).mockResolvedValue({ destination: "", fileBytes: 1 });
    await expect(
      scopedExportAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID),
    ).rejects.toThrow();
  });
});
