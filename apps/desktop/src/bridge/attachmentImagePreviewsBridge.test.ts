import { beforeEach, describe, expect, it, vi } from "vitest";
import nativeCleanImageSource from "../../../../crates/hub-app/src/clean_image.rs?raw";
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
  it("accepts nullable GIF or clean PNG/JPEG responses typed by their bytes", () => {
    expect(parseBoundedImageBytes(null)).toBeNull();
    expect(parseBoundedImageBytes(gif())?.mimeType).toBe("image/gif");
    expect(parseBoundedImageBytes(new Uint8Array([0x89, 0x50, 0x4e, 0x47, 13, 10, 26, 10]).buffer)?.mimeType).toBe("image/png");
    expect(parseBoundedImageBytes(new Uint8Array([0xff, 0xd8, 0xff, 0xe0]).buffer)?.mimeType).toBe("image/jpeg");
    // Native never hands over a WebP's own bytes any more.
    expect(() => parseBoundedImageBytes(new TextEncoder().encode("RIFF1234WEBPVP8L123456").buffer)).toThrow();
  });
  it("accepts exactly native's sanitized-output budget, which exceeds the 8 MiB source budget", () => {
    expect(nativeCleanImageSource).toContain("pub const CLEAN_GIF_OUTPUT_MAX_BYTES: usize = 24 * 1024 * 1024;");
    expect(BOUNDED_IMAGE_MAX_BYTES).toBe(24 * 1024 * 1024);
    const atBudget = new Uint8Array(BOUNDED_IMAGE_MAX_BYTES);
    atBudget.set(new TextEncoder().encode("GIF89a1234567"));
    expect(parseBoundedImageBytes(atBudget.buffer)?.mimeType).toBe("image/gif");
    const pastSource = new Uint8Array(8 * 1_048_576 + 1);
    pastSource.set(new TextEncoder().encode("GIF89a1234567"));
    expect(parseBoundedImageBytes(pastSource.buffer)?.mimeType).toBe("image/gif");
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
