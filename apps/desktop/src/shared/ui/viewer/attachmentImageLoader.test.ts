import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { attachmentSelectionImagePreview, storedAttachmentImagePreview } from "../../../bridge/attachmentImagePreviewsBridge";
import { attachmentSelectionThumbnail, storedAttachmentThumbnail } from "../../../bridge/attachmentThumbnailsBridge";
import { loadSelectionAttachmentImage, loadStoredAttachmentImage } from "./attachmentImageLoader";
import { prepareImageUrl } from "./imagePreview";

vi.mock("../../../bridge/attachmentImagePreviewsBridge", () => ({
  attachmentSelectionImagePreview: vi.fn(), storedAttachmentImagePreview: vi.fn(),
}));
vi.mock("../../../bridge/attachmentThumbnailsBridge", () => ({
  attachmentSelectionThumbnail: vi.fn(), storedAttachmentThumbnail: vi.fn(),
}));
vi.mock("./imagePreview", async (original) => ({
  ...await original<typeof import("./imagePreview")>(), prepareImageUrl: vi.fn(),
}));
const target = {
  kind: "directMessage" as const, peerAccountId: "1".repeat(64),
  deliveryId: "2".repeat(32), contentId: "3".repeat(64),
};
const source = { fileName: "motion.gif", mediaType: "image/gif" };
const photo = { fileName: "photo.jpg", mediaType: "image/jpeg" };
const selected = { kind: "directMessage" as const, peerAccountId: target.peerAccountId };
const selection = { selectionToken: `${"B".repeat(42)}A`, generation: 8 };
const PNG_BYTES = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3];
const thumbnail = () => ({ bytes: new Uint8Array(PNG_BYTES).buffer, width: 256, height: 128 });
beforeEach(async () => {
  vi.clearAllMocks();
  const actual = await vi.importActual<typeof import("./imagePreview")>("./imagePreview");
  vi.mocked(prepareImageUrl).mockImplementation(actual.prepareImageUrl);
});
afterEach(() => { vi.restoreAllMocks(); });

/** Counts the URLs the loader makes and frees, so a leak or a revoked hand-back shows. */
function urls(onCreate?: () => void) {
  const made: { url: string; blob: Blob }[] = [];
  const create = vi.spyOn(URL, "createObjectURL").mockImplementation((blob) => {
    onCreate?.();
    const url = `blob:thumb-${made.length}`;
    made.push({ url, blob: blob as Blob });
    return url;
  });
  const revoke = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => undefined);
  return { made, create, revoke };
}

describe("bounded native PNG thumbnails", () => {
  it("wraps stored PNG/JPEG thumbnail bytes in a Blob URL without re-encoding or a data URL", async () => {
    const lease = urls();
    vi.mocked(storedAttachmentThumbnail).mockResolvedValue(thumbnail());
    expect(await loadStoredAttachmentImage(photo, target, () => true, false)).toBe("blob:thumb-0");
    expect(lease.made).toHaveLength(1);
    expect(lease.made[0]!.blob.type).toBe("image/png");
    expect([...new Uint8Array(await lease.made[0]!.blob.arrayBuffer())]).toEqual(PNG_BYTES);
    expect(prepareImageUrl).toHaveBeenCalledWith(expect.any(ArrayBuffer), "image/png",
      expect.objectContaining({ still: false }));
    expect(storedAttachmentThumbnail).toHaveBeenCalledWith(target);
    expect(storedAttachmentImagePreview).not.toHaveBeenCalled();
    expect(lease.revoke).not.toHaveBeenCalled();
  });
  it("wraps a selected PNG/JPEG thumbnail bound to its selection generation and index", async () => {
    const lease = urls();
    vi.mocked(attachmentSelectionThumbnail).mockResolvedValue(thumbnail());
    expect(await loadSelectionAttachmentImage({ fileName: "scan.png", mediaType: "" },
      selected, selection, 3, () => true)).toBe("blob:thumb-0");
    expect(attachmentSelectionThumbnail).toHaveBeenCalledWith(selected, selection, 3);
    expect(attachmentSelectionImagePreview).not.toHaveBeenCalled();
    expect(lease.made[0]!.blob.type).toBe("image/png");
  });
  it("asks native for nothing when the consumer is not live", async () => {
    const lease = urls();
    expect(await loadStoredAttachmentImage(photo, target, () => false, true)).toBeNull();
    expect(await loadSelectionAttachmentImage(photo, selected, selection, 0, () => false)).toBeNull();
    expect(storedAttachmentThumbnail).not.toHaveBeenCalled();
    expect(attachmentSelectionThumbnail).not.toHaveBeenCalled();
    expect(lease.create).not.toHaveBeenCalled();
  });
  it("allocates no URL when the consumer retires during the native wait", async () => {
    const lease = urls();
    let live = true;
    vi.mocked(storedAttachmentThumbnail).mockImplementation(async () => { live = false; return thumbnail(); });
    expect(await loadStoredAttachmentImage(photo, target, () => live, true)).toBeNull();
    live = true;
    vi.mocked(attachmentSelectionThumbnail).mockImplementation(async () => { live = false; return thumbnail(); });
    expect(await loadSelectionAttachmentImage(photo, selected, selection, 0, () => live)).toBeNull();
    expect(lease.create).not.toHaveBeenCalled();
  });
  it("revokes a thumbnail URL whose consumer retired after allocation, never handing it back", async () => {
    let live = true;
    const lease = urls(() => { queueMicrotask(() => { live = false; }); });
    vi.mocked(storedAttachmentThumbnail).mockResolvedValue(thumbnail());
    expect(await loadStoredAttachmentImage(photo, target, () => live, true)).toBeNull();
    expect(lease.made).toHaveLength(1);
    expect(lease.revoke).toHaveBeenCalledTimes(1);
    expect(lease.revoke).toHaveBeenCalledWith("blob:thumb-0");
  });
  it("keeps a native refusal as the glyph fallback and lets native errors reach the owner", async () => {
    const lease = urls();
    vi.mocked(storedAttachmentThumbnail).mockResolvedValue(null);
    expect(await loadStoredAttachmentImage(photo, target, () => true, true)).toBeNull();
    vi.mocked(attachmentSelectionThumbnail).mockResolvedValue(null);
    expect(await loadSelectionAttachmentImage(photo, selected, selection, 0, () => true)).toBeNull();
    vi.mocked(storedAttachmentThumbnail).mockRejectedValue({ code: "attachment_not_downloaded" });
    await expect(loadStoredAttachmentImage(photo, target, () => true, true))
      .rejects.toEqual({ code: "attachment_not_downloaded" });
    expect(lease.create).not.toHaveBeenCalled();
  });
});

describe("bounded attachment image loading", () => {
  it("does not request native bytes offscreen, or create URL after late native completion", async () => {
    expect(await loadStoredAttachmentImage(source, target, () => false, false)).toBeNull();
    expect(storedAttachmentImagePreview).not.toHaveBeenCalled();
    let live = true;
    vi.mocked(storedAttachmentImagePreview).mockImplementation(async () => {
      live = false; return { bytes: new ArrayBuffer(16), mimeType: "image/gif" };
    });
    expect(await loadStoredAttachmentImage(source, target, () => live, false)).toBeNull();
    expect(prepareImageUrl).not.toHaveBeenCalled();
  });
  it("revokes a prepared URL whose consumer retired during the return boundary", async () => {
    let live = true;
    vi.mocked(storedAttachmentImagePreview).mockResolvedValue({ bytes: new ArrayBuffer(16), mimeType: "image/gif" });
    vi.mocked(prepareImageUrl).mockImplementation(async () => { live = false; return "blob:late"; });
    const revoke = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => undefined);
    expect(await loadStoredAttachmentImage(source, target, () => live, false)).toBeNull();
    expect(revoke).toHaveBeenCalledWith("blob:late");
  });
  it("animates an inline GIF at the inline bound unless reduced motion asks for a still frame", async () => {
    vi.mocked(storedAttachmentImagePreview).mockResolvedValue({ bytes: new ArrayBuffer(16), mimeType: "image/gif" });
    vi.mocked(prepareImageUrl).mockResolvedValue("blob:inline");
    expect(await loadStoredAttachmentImage(source, target, () => true, false, 1024)).toBe("blob:inline");
    expect(prepareImageUrl).toHaveBeenLastCalledWith(expect.any(ArrayBuffer), "image/gif",
      expect.objectContaining({ still: false, maxAxis: 1024 }));
    await loadStoredAttachmentImage(source, target, () => true, true, 1024);
    expect(prepareImageUrl).toHaveBeenLastCalledWith(expect.any(ArrayBuffer), "image/gif",
      expect.objectContaining({ still: true, maxAxis: 1024 }));
    expect(storedAttachmentThumbnail).not.toHaveBeenCalled();
  });
  it("uses a static 256px frame of the clean copy native made of a selected WebP and binds its selection index", async () => {
    vi.mocked(attachmentSelectionImagePreview).mockResolvedValue({ bytes: new ArrayBuffer(16), mimeType: "image/png" });
    vi.mocked(prepareImageUrl).mockResolvedValue("blob:static");
    expect(await loadSelectionAttachmentImage({ fileName: "photo.webp", mediaType: "" },
      selected, selection, 2, () => true)).toBe("blob:static");
    expect(attachmentSelectionImagePreview).toHaveBeenCalledWith(selected, selection, 2);
    expect(prepareImageUrl).toHaveBeenCalledWith(expect.any(ArrayBuffer), "image/png",
      expect.objectContaining({ still: true, maxAxis: 256 }));
    expect(attachmentSelectionThumbnail).not.toHaveBeenCalled();
  });
});
