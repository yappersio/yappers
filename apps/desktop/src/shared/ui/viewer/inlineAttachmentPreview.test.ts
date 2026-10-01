import { describe, expect, it, vi } from "vitest";

import { INLINE_ATTACHMENT_MAX_BYTES, inlineAttachmentKind, loadInlineAttachment } from "./inlineAttachmentPreview";

describe("inline attachment budget", () => {
  const source = () => ({ fileName: "song.ogg", mediaType: "audio/ogg", sizeBytes: 40,
    load: vi.fn(async () => new Uint8Array([1, 2]).buffer) });
  it.each([INLINE_ATTACHMENT_MAX_BYTES + 1, 0, -1, Number.NaN, Infinity])(
    "never fetches or reads plaintext outside the automatic cap (%s)", async (sizeBytes) => {
      const file = { ...source(), sizeBytes };
      const download = vi.fn(async () => true);
      expect(await loadInlineAttachment(file, download)).toBeNull();
      expect(download).not.toHaveBeenCalled();
      expect(file.load).not.toHaveBeenCalled();
    },
  );
  it("accepts the exact cap, uses the file type, and rejects non-media", () => {
    expect(inlineAttachmentKind({ ...source(), sizeBytes: INLINE_ATTACHMENT_MAX_BYTES })).toBe("audio");
    expect(inlineAttachmentKind({ ...source(), fileName: "photo.png", mediaType: "image/png" })).toBe("image");
    expect(inlineAttachmentKind({ ...source(), fileName: "song.ogg", mediaType: "audio/ogg" })).toBe("audio");
    expect(inlineAttachmentKind({ ...source(), fileName: "notes.txt", mediaType: "text/plain" })).toBeNull();
  });
  it("does not read plaintext after failed or departed downloads", async () => {
    const file = source();
    expect(await loadInlineAttachment(file, async () => false)).toBeNull();
    let live = true;
    expect(await loadInlineAttachment(file, async () => { live = false; return true; }, () => live)).toBeNull();
    expect(file.load).not.toHaveBeenCalled();
  });
  it("drops departed plaintext and rejects oversized actual bytes without creating a URL", async () => {
    let live = true;
    const create = vi.spyOn(URL, "createObjectURL");
    const file = { ...source(), load: vi.fn(async () => { live = false; return new Uint8Array([1]).buffer; }) };
    expect(await loadInlineAttachment(file, undefined, () => live)).toBeNull();
    expect(await loadInlineAttachment({ ...source(), load: async () => new ArrayBuffer(INLINE_ATTACHMENT_MAX_BYTES + 1) })).toBeNull();
    expect(create).not.toHaveBeenCalled();
    create.mockRestore();
  });
  it("creates a local media URL only after a successful bounded read", async () => {
    const file = source();
    const download = vi.fn(async () => true);
    const result = await loadInlineAttachment(file, download);
    expect(result?.kind).toBe("audio");
    expect(download).toHaveBeenCalledOnce();
    expect(file.load).toHaveBeenCalledOnce();
    if (result !== null) URL.revokeObjectURL(result.url);
  });
  it("loads images through the bounded native thumbnail, never the full plaintext preview", async () => {
    const file = { ...source(), fileName: "photo.png", mediaType: "image/png" };
    const download = vi.fn(async () => true);
    expect(await loadInlineAttachment(file, download)).toBeNull();
    expect(download).not.toHaveBeenCalled();
    const thumbnail = vi.fn(async () => "data:image/png;base64,safe");
    expect(await loadInlineAttachment(file, download, () => true, thumbnail)).toEqual({
      kind: "image", url: "data:image/png;base64,safe",
    });
    expect(file.load).not.toHaveBeenCalled();
    expect(thumbnail).toHaveBeenCalledOnce();
    expect(await loadInlineAttachment(file, download, () => true, async () => null)).toBeNull();
    expect(file.load).not.toHaveBeenCalled();
  });
  it("accepts GIF/static WebP only through a bounded image loader", async () => {
    for (const mediaType of ["image/gif", "image/webp"]) {
      const file = { ...source(), fileName: "image", mediaType };
      expect(inlineAttachmentKind(file)).toBe("image");
      expect(await loadInlineAttachment(file)).toBeNull();
      expect(file.load).not.toHaveBeenCalled();
    }
  });
  it("revokes a blob URL returned after the image consumer departed", async () => {
    let live = true;
    const release = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => undefined);
    const file = { ...source(), fileName: "motion.gif", mediaType: "image/gif" };
    expect(await loadInlineAttachment(file, undefined, () => live, async () => {
      live = false; return "blob:late";
    })).toBeNull();
    expect(release).toHaveBeenCalledWith("blob:late");
    release.mockRestore();
  });
});
