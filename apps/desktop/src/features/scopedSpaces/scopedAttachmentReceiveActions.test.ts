import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedExportAttachment, scopedFetchAttachment } from "../../bridge/scopedAttachmentsBridge";

import { downloadScopedAttachment, saveScopedAttachment } from "./scopedAttachmentReceiveActions";

vi.mock("../../bridge/scopedAttachmentsBridge", () => ({
  scopedFetchAttachment: vi.fn(),
  scopedExportAttachment: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const CREATE_OPERATION_ID = "3".repeat(64);
const ORIGIN_OPERATION_ID = "4".repeat(64);

beforeEach(() => {
  vi.mocked(scopedFetchAttachment).mockReset();
  vi.mocked(scopedExportAttachment).mockReset();
});

describe("downloadScopedAttachment", () => {
  it("calls scopedFetchAttachment with the exact space/channel/message/attachment ids", async () => {
    vi.mocked(scopedFetchAttachment).mockResolvedValue({
      fetched: true,
      contentId: null,
      ciphertextBlobHash: null,
      ciphertextBytes: null,
      providerAccountId: null,
    });
    const result = await downloadScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID);
    expect(scopedFetchAttachment).toHaveBeenCalledWith(
      SPACE_ID,
      CHANNEL_ID,
      CREATE_OPERATION_ID,
      ORIGIN_OPERATION_ID,
    );
    expect(result).toEqual({ ok: true });
  });

  it("never marks it downloaded on failure -- it reports the error code instead", async () => {
    vi.mocked(scopedFetchAttachment).mockRejectedValue({ code: "scoped_network_unavailable" });
    const result = await downloadScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID);
    expect(result).toEqual({ ok: false, errorCode: "scoped_network_unavailable" });
  });
});

describe("saveScopedAttachment", () => {
  it("calls scopedExportAttachment with the exact ids and reports the destination", async () => {
    vi.mocked(scopedExportAttachment).mockResolvedValue({ destination: "C:\\exports\\file.txt", fileBytes: 12 });
    const result = await saveScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID);
    expect(scopedExportAttachment).toHaveBeenCalledWith(
      SPACE_ID,
      CHANNEL_ID,
      CREATE_OPERATION_ID,
      ORIGIN_OPERATION_ID,
    );
    expect(result).toEqual({ ok: true, destination: "C:\\exports\\file.txt" });
  });

  it("reports a null destination when the user cancels the folder picker", async () => {
    vi.mocked(scopedExportAttachment).mockResolvedValue(null);
    const result = await saveScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID);
    expect(result).toEqual({ ok: true, destination: null });
  });

  it("surfaces an export failure's error code", async () => {
    vi.mocked(scopedExportAttachment).mockRejectedValue({ code: "scoped_storage_unavailable" });
    const result = await saveScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID);
    expect(result).toEqual({ ok: false, errorCode: "scoped_storage_unavailable" });
  });
});
