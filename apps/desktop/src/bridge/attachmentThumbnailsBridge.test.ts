import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { attachmentSelectionThumbnail, storedAttachmentThumbnail } from "./attachmentThumbnailsBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const selection = { selectionToken: `${"B".repeat(42)}A`, generation: 4 };
const target = { kind: "spaceChannel" as const, spaceId: "1".repeat(64), channelId: "2".repeat(64) };
const png = { bytesBase64: btoa("\x89PNG\r\n\x1a\n"), mimeType: "image/png", width: 128, height: 64 };
beforeEach(() => vi.mocked(invoke).mockReset());

describe("attachmentSelectionThumbnail", () => {
  it("binds Space and DM thumbnails to the selection generation and index", async () => {
    vi.mocked(invoke).mockResolvedValue(png);
    for (const scope of [target, { kind: "directMessage" as const, peerAccountId: "3".repeat(64) }]) {
      expect(await attachmentSelectionThumbnail(scope, selection, 2)).toEqual({
        url: `data:image/png;base64,${png.bytesBase64}`, width: 128, height: 64,
      });
      expect(invoke).toHaveBeenLastCalledWith("attachment_selection_thumbnail", {
        target: scope, ...selection, attachmentIndex: 2,
      });
    }
  });
  it("keeps unsupported or undecodable selection files as the glyph fallback", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    expect(await attachmentSelectionThumbnail(target, selection, 0)).toBeNull();
  });
  it.each([{ ...png, width: 257 }, { ...png, height: 0 }, { ...png, mimeType: "text/html" },
    { ...png, bytesBase64: btoa("not a PNG") }, { ...png, bytesBase64: "!" },
    { ...png, bytesBase64: "A".repeat(500_000) }, { ...png, path: "private" }])(
    "rejects unbounded or unexpected thumbnail responses", async (response) => {
      vi.mocked(invoke).mockResolvedValue(response);
      await expect(attachmentSelectionThumbnail(target, selection, 0)).rejects.toThrow();
    },
  );
  it("rejects invalid identity/generation/index before native work", async () => {
    await expect(attachmentSelectionThumbnail(target, { ...selection, generation: -1 }, 0)).rejects.toThrow();
    await expect(attachmentSelectionThumbnail(target, selection, -1)).rejects.toThrow();
    await expect(attachmentSelectionThumbnail(target, { ...selection, selectionToken: "A".repeat(43) }, 0)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("storedAttachmentThumbnail", () => {
  it("passes each authorized stored attachment identity through without requesting full bytes", async () => {
    vi.mocked(invoke).mockResolvedValue(png);
    for (const scope of [{ ...target, createOperationId: "4".repeat(64), originOperationId: "5".repeat(64) },
      { kind: "directMessage" as const, peerAccountId: "3".repeat(64), deliveryId: "6".repeat(32), contentId: "7".repeat(64) }]) {
      expect((await storedAttachmentThumbnail(scope))?.url).toBe(`data:image/png;base64,${png.bytesBase64}`);
      expect(invoke).toHaveBeenLastCalledWith("attachment_stored_thumbnail", { target: scope });
    }
  });
  it("keeps authorization/not-downloaded errors intact and accepts bounded decode fallback", async () => {
    const scope = { ...target, createOperationId: "4".repeat(64), originOperationId: "5".repeat(64) };
    vi.mocked(invoke).mockRejectedValueOnce({ code: "scoped_attachment_not_downloaded" });
    await expect(storedAttachmentThumbnail(scope)).rejects.toEqual({ code: "scoped_attachment_not_downloaded" });
    vi.mocked(invoke).mockResolvedValueOnce(null);
    expect(await storedAttachmentThumbnail(scope)).toBeNull();
  });
  it("rejects malformed stored identities before the command", async () => {
    await expect(storedAttachmentThumbnail({ kind: "directMessage", peerAccountId: "3".repeat(64),
      deliveryId: "6".repeat(64), contentId: "7".repeat(64) })).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});
