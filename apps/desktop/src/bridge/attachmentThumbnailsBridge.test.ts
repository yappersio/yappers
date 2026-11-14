import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { attachmentSelectionThumbnail, storedAttachmentThumbnail } from "./attachmentThumbnailsBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const selection = { selectionToken: `${"B".repeat(42)}A`, generation: 4 };
const target = { kind: "spaceChannel" as const, spaceId: "1".repeat(64), channelId: "2".repeat(64) };
const SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
/** A PNG's first bytes: the signature, then an IHDR chunk naming `width` x `height`. */
const png = (width = 128, height = 64, length = 33) => {
  const bytes = new Uint8Array(length);
  bytes.set(SIGNATURE);
  const view = new DataView(bytes.buffer);
  view.setUint32(8, 13);
  bytes.set([0x49, 0x48, 0x44, 0x52], 12);
  view.setUint32(16, width);
  if (length >= 24) view.setUint32(20, height);
  return bytes.buffer;
};
beforeEach(() => vi.mocked(invoke).mockReset());

describe("attachmentSelectionThumbnail", () => {
  it("binds Space and DM thumbnails to the selection generation and index", async () => {
    for (const scope of [target, { kind: "directMessage" as const, peerAccountId: "3".repeat(64) }]) {
      const bytes = png();
      vi.mocked(invoke).mockResolvedValue(bytes);
      expect(await attachmentSelectionThumbnail(scope, selection, 2)).toEqual({ bytes, width: 128, height: 64 });
      expect(invoke).toHaveBeenLastCalledWith("attachment_selection_thumbnail", {
        target: scope, ...selection, attachmentIndex: 2,
      });
    }
  });
  it("keeps unsupported or undecodable selection files as the glyph fallback", async () => {
    vi.mocked(invoke).mockResolvedValue(new ArrayBuffer(0));
    expect(await attachmentSelectionThumbnail(target, selection, 0)).toBeNull();
  });
  it.each([png(257, 64), png(128, 0), new TextEncoder().encode("not a PNG at all, not one bit").buffer,
    png(128, 64, 20), "bytes", null, { bytesBase64: "" }])(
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

describe("thumbnail bytes", () => {
  it("hands over the exact native bytes and allocates no URL at the bridge boundary", async () => {
    const bytes = png();
    vi.mocked(invoke).mockResolvedValue(bytes);
    const create = vi.spyOn(URL, "createObjectURL");
    const result = await attachmentSelectionThumbnail(target, selection, 0);
    expect(result?.bytes).toBe(bytes);
    expect(Object.keys(result!).sort()).toEqual(["bytes", "height", "width"]);
    expect(create).not.toHaveBeenCalled();
    create.mockRestore();
  });
  it("accepts the 320 KiB bound and rejects one byte over it", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(png(128, 64, 320 * 1_024));
    expect((await attachmentSelectionThumbnail(target, selection, 0))?.bytes.byteLength).toBe(320 * 1_024);
    vi.mocked(invoke).mockResolvedValueOnce(png(128, 64, 320 * 1_024 + 1));
    await expect(attachmentSelectionThumbnail(target, selection, 0)).rejects.toThrow();
  });
  it("accepts the 256 px bound on both axes", async () => {
    vi.mocked(invoke).mockResolvedValue(png(256, 256));
    expect(await storedAttachmentThumbnail({ ...target, createOperationId: "4".repeat(64),
      originOperationId: "5".repeat(64) })).toMatchObject({ width: 256, height: 256 });
  });
});

describe("storedAttachmentThumbnail", () => {
  it("passes each authorized stored attachment identity through without requesting full bytes", async () => {
    for (const scope of [{ ...target, createOperationId: "4".repeat(64), originOperationId: "5".repeat(64) },
      { kind: "directMessage" as const, peerAccountId: "3".repeat(64), deliveryId: "6".repeat(32), contentId: "7".repeat(64) }]) {
      const bytes = png();
      vi.mocked(invoke).mockResolvedValue(bytes);
      expect(await storedAttachmentThumbnail(scope)).toEqual({ bytes, width: 128, height: 64 });
      expect(invoke).toHaveBeenLastCalledWith("attachment_stored_thumbnail", { target: scope });
    }
  });
  it("keeps authorization/not-downloaded errors intact and accepts bounded decode fallback", async () => {
    const scope = { ...target, createOperationId: "4".repeat(64), originOperationId: "5".repeat(64) };
    vi.mocked(invoke).mockRejectedValueOnce({ code: "scoped_attachment_not_downloaded" });
    await expect(storedAttachmentThumbnail(scope)).rejects.toEqual({ code: "scoped_attachment_not_downloaded" });
    vi.mocked(invoke).mockResolvedValueOnce(new ArrayBuffer(0));
    expect(await storedAttachmentThumbnail(scope)).toBeNull();
  });
  it("rejects malformed stored identities before the command", async () => {
    await expect(storedAttachmentThumbnail({ kind: "directMessage", peerAccountId: "3".repeat(64),
      deliveryId: "6".repeat(64), contentId: "7".repeat(64) })).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});
