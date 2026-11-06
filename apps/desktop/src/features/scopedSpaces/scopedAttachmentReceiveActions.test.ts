import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedCancelAttachmentWait,
  scopedExportAttachment,
  scopedFetchAttachment,
} from "../../bridge/scopedAttachmentsBridge";
import { scopedSpacesMessages as english } from "../../i18n/catalogs/en/scopedSpaces";
import { scopedSpacesMessages as turkish } from "../../i18n/catalogs/tr/scopedSpaces";

import { cancelScopedAttachmentWait, downloadScopedAttachment, saveScopedAttachment } from "./scopedAttachmentReceiveActions";
import { uiSound } from "../../app/sounds/uiSounds";

vi.mock("../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));

vi.mock("../../bridge/scopedAttachmentsBridge", () => ({
  SCOPED_FETCH_CANCELLED_CODE: "attachment_fetch_cancelled",
  scopedCancelAttachmentFetch: vi.fn(),
  scopedFetchAttachment: vi.fn(),
  scopedExportAttachment: vi.fn(),
  scopedCancelAttachmentWait: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const CREATE_OPERATION_ID = "3".repeat(64);
const ORIGIN_OPERATION_ID = "4".repeat(64);
const DOWNLOAD_METADATA = { fileName: "file.txt", mediaType: "text/plain", plaintextBytes: 12 };

beforeEach(() => {
  vi.mocked(uiSound).mockClear();
  vi.mocked(scopedFetchAttachment).mockReset();
  vi.mocked(scopedExportAttachment).mockReset();
  vi.mocked(scopedCancelAttachmentWait).mockReset();
});

describe("downloadScopedAttachment", () => {
  it("passes automatic purpose and frozen raw metadata without a download sound", async () => {
    vi.mocked(scopedFetchAttachment).mockResolvedValue({ fetched: true, waiting: false } as never);
    const expected = { fileName: "picture\u061c.png", mediaType: "IMAGE/PNG", plaintextBytes: 12 };
    const result = await downloadScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, "automatic", expected);
    expected.fileName = "changed";
    expect(result).toEqual({ ok: true, waiting: false });
    expect(scopedFetchAttachment).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, "automatic",
      { fileName: "picture\u061c.png", mediaType: "IMAGE/PNG", plaintextBytes: 12 });
    expect(Object.isFrozen(vi.mocked(scopedFetchAttachment).mock.calls[0]![5])).toBe(true);
    expect(uiSound).not.toHaveBeenCalled();
  });
  it("calls scopedFetchAttachment with the exact space/channel/message/attachment ids", async () => {
    vi.mocked(scopedFetchAttachment).mockResolvedValue({
      fetched: true,
      waiting: false,
      contentId: null,
      ciphertextBlobHash: null,
      ciphertextBytes: null,
      providerAccountId: null,
    });
    const result = await downloadScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, "manual", DOWNLOAD_METADATA);
    expect(scopedFetchAttachment).toHaveBeenCalledWith(
      SPACE_ID,
      CHANNEL_ID,
      CREATE_OPERATION_ID,
      ORIGIN_OPERATION_ID,
      "manual", DOWNLOAD_METADATA,
    );
    expect(result).toEqual({ ok: true, waiting: false });
    expect(uiSound).toHaveBeenCalledWith("transferDone");
  });

  it("reports a file waiting for a holder as waiting, not as a failure or a finished download", async () => {
    vi.mocked(scopedFetchAttachment).mockResolvedValue({
      fetched: false,
      waiting: true,
      contentId: null,
      ciphertextBlobHash: null,
      ciphertextBytes: null,
      providerAccountId: null,
    });
    const result = await downloadScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, "manual", DOWNLOAD_METADATA);
    expect(result).toEqual({ ok: true, waiting: true });
    expect(uiSound).not.toHaveBeenCalled();
  });

  it("never marks it downloaded on failure -- it reports the error code instead", async () => {
    vi.mocked(scopedFetchAttachment).mockRejectedValue({ code: "scoped_network_unavailable" });
    const result = await downloadScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, "manual", DOWNLOAD_METADATA);
    expect(result).toEqual({ ok: false, errorCode: "scoped_network_unavailable" });
  });

  it("reports a fetch the reader cancelled as cancelled, with no failure event", async () => {
    vi.mocked(scopedFetchAttachment).mockRejectedValue({ code: "attachment_fetch_cancelled" });
    const result = await downloadScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, "manual", DOWNLOAD_METADATA);
    expect(result).toEqual({ ok: false, errorCode: "attachment_fetch_cancelled", cancelled: true });
    expect(uiSound).not.toHaveBeenCalled();
  });

  it("preserves each attachment failure and gives distinct recovery messages in both languages", async () => {
    const codes = [
      "scoped_attachment_content_unavailable",
      "scoped_attachment_no_connected_peer",
      "scoped_attachment_peers_refused",
      "scoped_attachment_transfers_failed",
    ];
    for (const code of codes) {
      vi.mocked(scopedFetchAttachment).mockRejectedValueOnce({ code });
      const result = await downloadScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, "manual", DOWNLOAD_METADATA);
      expect(result).toEqual({ ok: false, errorCode: code });
    }
    for (const catalog of [english, turkish]) {
      const messages = codes.map((code) => catalog.errorMessage(code));
      expect(new Set(messages).size).toBe(codes.length);
      for (const message of messages) {
        expect(message).not.toBe(catalog.errorMessage("scoped_network_unavailable"));
        expect(message).not.toBe(catalog.errorMessage(null));
      }
    }
  });
});

describe("cancelScopedAttachmentWait", () => {
  it("passes the exact ids and reports a refusal by its code", async () => {
    vi.mocked(scopedCancelAttachmentWait).mockResolvedValue(true);
    expect(await cancelScopedAttachmentWait(SPACE_ID, CHANNEL_ID, ORIGIN_OPERATION_ID)).toEqual({ ok: true });
    expect(scopedCancelAttachmentWait).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, ORIGIN_OPERATION_ID);
    vi.mocked(scopedCancelAttachmentWait).mockRejectedValue({ code: "scoped_invalid_input" });
    expect(await cancelScopedAttachmentWait(SPACE_ID, CHANNEL_ID, ORIGIN_OPERATION_ID))
      .toEqual({ ok: false, errorCode: "scoped_invalid_input" });
  });
});

describe("saveScopedAttachment", () => {
  const expectedMetadata = { fileName: "file.txt", mediaType: "text/plain", plaintextBytes: 12 };
  it("calls scopedExportAttachment with the exact ids and reports the destination", async () => {
    vi.mocked(scopedExportAttachment).mockResolvedValue({ destination: "C:\\exports\\file.txt", fileBytes: 12 });
    const result = await saveScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, expectedMetadata);
    expect(scopedExportAttachment).toHaveBeenCalledWith(
      SPACE_ID,
      CHANNEL_ID,
      CREATE_OPERATION_ID,
      ORIGIN_OPERATION_ID,
      expectedMetadata,
    );
    expect(result).toEqual({ ok: true, destination: "C:\\exports\\file.txt" });
  });

  it("reports a null destination when the user cancels the folder picker", async () => {
    vi.mocked(scopedExportAttachment).mockResolvedValue(null);
    const result = await saveScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, expectedMetadata);
    expect(result).toEqual({ ok: true, destination: null });
  });

  it("surfaces an export failure's error code", async () => {
    vi.mocked(scopedExportAttachment).mockRejectedValue({ code: "scoped_storage_unavailable" });
    const result = await saveScopedAttachment(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, ORIGIN_OPERATION_ID, expectedMetadata);
    expect(result).toEqual({ ok: false, errorCode: "scoped_storage_unavailable" });
  });
});
