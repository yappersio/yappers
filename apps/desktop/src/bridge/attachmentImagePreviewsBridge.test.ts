import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import {
  attachmentSelectionImagePreview,
  BOUNDED_IMAGE_MAX_BYTES,
  parseBoundedImageBytes,
  storedAttachmentImagePreview,
} from "./attachmentImagePreviewsBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const gif = () => new TextEncoder().encode("GIF89a1234567890").buffer;
const stored = {
  kind: "directMessage" as const,
  peerAccountId: "1".repeat(64),
  deliveryId: "2".repeat(32),
  contentId: "3".repeat(64),
};
beforeEach(() => { vi.mocked(invoke).mockReset(); });

describe("bounded native image bytes", () => {
  it("accepts nullable raw GIF/static WebP responses without using claimed MIME", () => {
    expect(parseBoundedImageBytes(null)).toBeNull();
    expect(parseBoundedImageBytes(gif())?.mimeType).toBe("image/gif");
    const webp = new TextEncoder().encode("RIFF1234WEBPVP8L123456").buffer;
    expect(parseBoundedImageBytes(webp)?.mimeType).toBe("image/webp");
  });
  it.each([{}, [], new Uint8Array([1]), new ArrayBuffer(0),
    new ArrayBuffer(BOUNDED_IMAGE_MAX_BYTES + 1), new TextEncoder().encode("<svg>unsafe</svg>").buffer])(
    "rejects malformed/oversized transport before browser decode (%s)", (value) => {
      expect(() => parseBoundedImageBytes(value)).toThrow();
    },
  );
  it("binds selection index and generation to the unchanged strict picker target", async () => {
    vi.mocked(invoke).mockResolvedValue(gif());
    const target = { kind: "directMessage" as const, peerAccountId: "1".repeat(64) };
    const selection = { selectionToken: `${"B".repeat(42)}A`, generation: 7 };
    expect((await attachmentSelectionImagePreview(target, selection, 2))?.mimeType).toBe("image/gif");
    expect(invoke).toHaveBeenCalledWith("attachment_selection_image_preview", {
      target, ...selection, attachmentIndex: 2,
    });
    vi.mocked(invoke).mockClear();
    await expect(attachmentSelectionImagePreview(target, selection, -1)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
  it("rejects invalid stored reference before IPC and keeps native authority errors", async () => {
    await expect(storedAttachmentImagePreview({ ...stored, deliveryId: "wrong" })).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
    vi.mocked(invoke).mockRejectedValue({ code: "dm_attachment_not_downloaded" });
    await expect(storedAttachmentImagePreview(stored)).rejects.toEqual({
      code: "dm_attachment_not_downloaded",
    });
  });
});
