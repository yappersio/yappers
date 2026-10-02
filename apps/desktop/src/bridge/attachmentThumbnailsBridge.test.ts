import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { attachmentSelectionThumbnail, storedAttachmentThumbnail } from "./attachmentThumbnailsBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const selection = { selectionToken: `${"B".repeat(42)}A`, generation: 4 };
const target = { kind: "spaceChannel" as const, spaceId: "1".repeat(64), channelId: "2".repeat(64) };
const SIGNATURE = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
const png = { bytesBase64: btoa("\x89PNG\r\n\x1a\n"), mimeType: "image/png", width: 128, height: 64 };
const encode = (bytes: Uint8Array) => {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary);
};
beforeEach(() => vi.mocked(invoke).mockReset());

describe("attachmentSelectionThumbnail", () => {
  it("binds Space and DM thumbnails to the selection generation and index", async () => {
    vi.mocked(invoke).mockResolvedValue(png);
    for (const scope of [target, { kind: "directMessage" as const, peerAccountId: "3".repeat(64) }]) {
      expect(await attachmentSelectionThumbnail(scope, selection, 2)).toEqual({
        bytes: SIGNATURE.buffer, width: 128, height: 64,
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

describe("thumbnail bytes", () => {
  it("decodes the exact validated PNG bytes and allocates no URL at the bridge boundary", async () => {
    const body = new Uint8Array([...SIGNATURE, 0, 0, 0, 13, 0xff, 0x80, 0x00]);
    vi.mocked(invoke).mockResolvedValue({ ...png, bytesBase64: encode(body) });
    const create = vi.spyOn(URL, "createObjectURL");
    const result = await attachmentSelectionThumbnail(target, selection, 0);
    expect(result?.bytes).toBeInstanceOf(ArrayBuffer);
    expect([...new Uint8Array(result!.bytes)]).toEqual([...body]);
    expect(Object.keys(result!).sort()).toEqual(["bytes", "height", "width"]);
    expect(create).not.toHaveBeenCalled();
    create.mockRestore();
  });
  it("accepts the 320 KiB bound and rejects one byte over it", async () => {
    const at = new Uint8Array(320 * 1_024);
    at.set(SIGNATURE);
    vi.mocked(invoke).mockResolvedValueOnce({ ...png, bytesBase64: encode(at) });
    expect((await attachmentSelectionThumbnail(target, selection, 0))?.bytes.byteLength).toBe(320 * 1_024);
    const over = new Uint8Array(320 * 1_024 + 1);
    over.set(SIGNATURE);
    vi.mocked(invoke).mockResolvedValueOnce({ ...png, bytesBase64: encode(over) });
    await expect(attachmentSelectionThumbnail(target, selection, 0)).rejects.toThrow();
  });
  it("accepts the 256 px bound on both axes", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...png, width: 256, height: 256 });
    expect(await storedAttachmentThumbnail({ ...target, createOperationId: "4".repeat(64),
      originOperationId: "5".repeat(64) })).toMatchObject({ width: 256, height: 256 });
  });
});

describe("storedAttachmentThumbnail", () => {
  it("passes each authorized stored attachment identity through without requesting full bytes", async () => {
    vi.mocked(invoke).mockResolvedValue(png);
    for (const scope of [{ ...target, createOperationId: "4".repeat(64), originOperationId: "5".repeat(64) },
      { kind: "directMessage" as const, peerAccountId: "3".repeat(64), deliveryId: "6".repeat(32), contentId: "7".repeat(64) }]) {
      expect(await storedAttachmentThumbnail(scope)).toEqual({ bytes: SIGNATURE.buffer, width: 128, height: 64 });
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
