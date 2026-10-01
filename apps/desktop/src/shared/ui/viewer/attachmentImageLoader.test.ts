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
beforeEach(() => { vi.clearAllMocks(); });
afterEach(() => { vi.restoreAllMocks(); });

describe("bounded attachment image loading", () => {
  it("keeps PNG/JPEG on the existing small native PNG path", async () => {
    vi.mocked(storedAttachmentThumbnail).mockResolvedValue({
      url: "data:image/png;base64,safe", width: 256, height: 128,
    });
    expect(await loadStoredAttachmentImage({ fileName: "photo.jpg", mediaType: "image/jpeg" },
      target, () => true, false)).toBe("data:image/png;base64,safe");
    expect(storedAttachmentImagePreview).not.toHaveBeenCalled();
    expect(prepareImageUrl).not.toHaveBeenCalled();
  });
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
  it("uses static 256px frame for selected GIF/WebP and binds its selection index", async () => {
    vi.mocked(attachmentSelectionImagePreview).mockResolvedValue({ bytes: new ArrayBuffer(16), mimeType: "image/webp" });
    vi.mocked(prepareImageUrl).mockResolvedValue("blob:static");
    const selected = { kind: "directMessage" as const, peerAccountId: target.peerAccountId };
    const selection = { selectionToken: `${"B".repeat(42)}A`, generation: 8 };
    expect(await loadSelectionAttachmentImage({ fileName: "photo.webp", mediaType: "" },
      selected, selection, 2, () => true)).toBe("blob:static");
    expect(attachmentSelectionImagePreview).toHaveBeenCalledWith(selected, selection, 2);
    expect(prepareImageUrl).toHaveBeenCalledWith(expect.any(ArrayBuffer), "image/webp",
      expect.objectContaining({ still: true, maxAxis: 256 }));
    expect(attachmentSelectionThumbnail).not.toHaveBeenCalled();
  });
});
