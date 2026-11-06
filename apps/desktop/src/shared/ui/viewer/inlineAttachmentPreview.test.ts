import { describe, expect, it, vi } from "vitest";

import { attachmentPresentation, INLINE_ATTACHMENT_MAX_BYTES, INLINE_TEXT_MAX_BYTES, inlineAttachmentKind,
  loadInlineAttachment } from "./inlineAttachmentPreview";
import type { AttachmentFetchPurpose, ExpectedAttachmentMetadata } from "../../files/attachmentSafety";

describe("inline attachment budget", () => {
  const source = () => ({ fileName: "song.ogg", mediaType: "audio/ogg", sizeBytes: 40,
    load: vi.fn(async () => new Uint8Array([1, 2]).buffer) });
  it.each([INLINE_ATTACHMENT_MAX_BYTES + 1, 0, -1, Number.NaN, Infinity])(
    "skips ineligible UI descriptors before invoking a download or plaintext read (%s)", async (sizeBytes) => {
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
    expect(inlineAttachmentKind({ ...source(), fileName: "clip.webm", mediaType: "video/webm" })).toBe("video");
    expect(inlineAttachmentKind({ ...source(), fileName: "notes.txt", mediaType: "text/plain" })).toBeNull();
  });
  it.each([
    ["photo.jfif", "application/octet-stream"], ["photo.jpe", ""], ["photo.pjpeg", "application/octet-stream"],
    ["photo", "image/pjpeg"], ["photo", "image/jpeg; charset=binary"], ["photo.JFIF", "image/jpeg"],
  ])("previews the JPEG variant %s (%s)", (fileName, mediaType) => {
    expect(inlineAttachmentKind({ ...source(), fileName, mediaType })).toBe("image");
  });
  it("leaves images the native side cannot decode to the file card", () => {
    expect(inlineAttachmentKind({ ...source(), fileName: "scan.tiff", mediaType: "image/tiff" })).toBeNull();
    expect(inlineAttachmentKind({ ...source(), fileName: "photo.heic", mediaType: "image/heic" })).toBeNull();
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

  it("marks automatic images and explicitly requested audio with different native fetch purposes", async () => {
    const audio = source();
    const image = { ...source(), fileName: "photo.png", mediaType: "image/png" };
    const download = vi.fn(async () => true);
    const audioResult = await loadInlineAttachment(audio, download);
    expect(download).toHaveBeenLastCalledWith("manual", {
      fileName: audio.fileName, mediaType: audio.mediaType, plaintextBytes: audio.sizeBytes,
    });
    if (audioResult !== null) URL.revokeObjectURL(audioResult.url);
    await loadInlineAttachment(image, download, () => true, async () => "data:image/png;base64,safe");
    expect(download).toHaveBeenLastCalledWith("automatic", {
      fileName: image.fileName, mediaType: image.mediaType, plaintextBytes: image.sizeBytes,
    });
  });

  it("freezes raw decision metadata before a delayed download rejects descriptor drift", async () => {
    const file = { ...source(), fileName: "photo\u061c.png", mediaType: "IMAGE/PNG" };
    let finish!: (value: boolean) => void;
    const thumbnail = vi.fn(async () => "data:image/png;base64,safe");
    const download = vi.fn((_purpose: AttachmentFetchPurpose, expected: ExpectedAttachmentMetadata) => {
      expect(Object.isFrozen(expected)).toBe(true);
      return new Promise<boolean>((resolve) => { finish = resolve; });
    });
    const loading = loadInlineAttachment(file, download, () => true, thumbnail);
    file.fileName = "changed.exe";
    file.mediaType = "application/x-msdownload";
    file.sizeBytes = INLINE_ATTACHMENT_MAX_BYTES + 1;
    expect(download).toHaveBeenCalledWith("automatic", {
      fileName: "photo\u061c.png", mediaType: "IMAGE/PNG", plaintextBytes: 40,
    });
    finish(false);
    expect(await loading).toBeNull();
    expect(thumbnail).not.toHaveBeenCalled();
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

describe("attachment presentation (test 0.0.1 #105)", () => {
  const file = (fileName: string, mediaType: string, sizeBytes = 2_048) => ({ fileName, mediaType, sizeBytes });
  it("draws a decodable picture as itself and every video and audio file as its tile and pill", () => {
    expect(attachmentPresentation(file("photo.jfif", "image/pjpeg"))).toBe("image");
    expect(attachmentPresentation(file("clip.mp4", "video/mp4"))).toBe("video");
    expect(attachmentPresentation(file("clip.mp4", "video/mp4", INLINE_ATTACHMENT_MAX_BYTES * 6))).toBe("video");
    expect(attachmentPresentation(file("song.mp3", "audio/mpeg", INLINE_ATTACHMENT_MAX_BYTES * 4))).toBe("audio");
  });
  it("gives small text and code files the preview row, and the rest one plain row", () => {
    expect(attachmentPresentation(file("notes.txt", "text/plain"))).toBe("text");
    expect(attachmentPresentation(file("config.json", "application/json"))).toBe("text");
    expect(attachmentPresentation(file("notes.txt", "text/plain", INLINE_TEXT_MAX_BYTES + 1))).toBe("file");
    expect(attachmentPresentation(file("photo.png", "image/png", INLINE_ATTACHMENT_MAX_BYTES + 1))).toBe("file");
    expect(attachmentPresentation(file("scan.tiff", "image/tiff"))).toBe("file");
    expect(attachmentPresentation(file("bundle.zip", "application/zip"))).toBe("file");
    expect(attachmentPresentation(file("empty.txt", "text/plain", 0))).toBe("file");
  });
});
