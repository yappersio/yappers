import { describe, expect, it, vi } from "vitest";

import type { HubMenuEntry } from "../primitive/menuModel";
import {
  ATTACHMENT_MENU_ATTRIBUTE,
  attachmentMenuActions,
  attachmentMenuAt,
  attachmentMenuKind,
  registerAttachmentMenu,
  withAttachmentMenu,
  type AttachmentMenuAbilities,
} from "./attachmentMenu";

const all: AttachmentMenuAbilities = {
  available: true, canSave: true, canOpenSystem: true, canCopyImage: true, canForward: true, canSaveSticker: true,
};

describe("a file's menu", () => {
  it("knows pictures, videos, audio, other files and stickers", () => {
    expect(attachmentMenuKind("cat.png", "image/png")).toBe("image");
    expect(attachmentMenuKind("clip.mp4", "video/mp4")).toBe("video");
    expect(attachmentMenuKind("song.mp3", "audio/mpeg")).toBe("audio");
    expect(attachmentMenuKind("notes.pdf", "application/pdf")).toBe("file");
    expect(attachmentMenuKind("sticker.webp", "image/webp", true)).toBe("sticker");
  });

  it("offers per kind: picture, media and files, sticker", () => {
    expect(attachmentMenuActions("image", all)).toEqual(["copy-image", "save-as", "open-system", "forward"]);
    expect(attachmentMenuActions("video", all)).toEqual(["save-as", "open-system", "forward"]);
    expect(attachmentMenuActions("audio", all)).toEqual(["save-as", "open-system", "forward"]);
    expect(attachmentMenuActions("file", all)).toEqual(["save-as", "open-system", "forward"]);
    expect(attachmentMenuActions("sticker", all)).toEqual(["save-sticker", "forward"]);
  });

  it("leaves out what this device cannot do", () => {
    // Desktop: no open-with path; a clipboard without pictures copies none.
    expect(attachmentMenuActions("image", { ...all, canOpenSystem: false, canCopyImage: false })).toEqual(["save-as", "forward"]);
    // Not downloaded: only Forward, which downloads first.
    expect(attachmentMenuActions("image", { ...all, available: false })).toEqual(["forward"]);
    // A newcomer's held file: no Save, no Forward.
    expect(attachmentMenuActions("file", { ...all, canSave: false, canForward: false, canOpenSystem: false })).toEqual([]);
  });

  it("opens the row's menu with the file's actions first when the pointer is on the file", () => {
    // No DOM here: a minimal Element whose `closest` finds the file root by the attribute.
    class FakeElement {
      constructor(readonly root: FakeElement | null) {}
      closest(selector: string): FakeElement | null {
        return selector === `[${ATTACHMENT_MENU_ATTRIBUTE}]` ? this.root : null;
      }
    }
    vi.stubGlobal("Element", FakeElement);
    const root = new FakeElement(null);
    const fileRoot = new FakeElement(root);
    Object.assign(root, { root });
    const inner = new FakeElement(root);
    const elsewhere = new FakeElement(null);
    const save: HubMenuEntry = { id: "file-save-as", label: "Save as…", onSelect: () => undefined };
    registerAttachmentMenu(root as unknown as Element, () => [save]);
    expect(attachmentMenuAt(inner as unknown as Element)).toEqual([save]);
    expect(attachmentMenuAt(fileRoot as unknown as Element)).toEqual([save]);
    expect(attachmentMenuAt(elsewhere as unknown as Element)).toBeNull();
    const reply: HubMenuEntry = { id: "reply", label: "Reply", onSelect: () => undefined };
    expect(withAttachmentMenu([reply], [save], "File")).toEqual([
      { kind: "group", id: "attachment", label: "File", items: [save] },
      { kind: "separator", id: "attachment-end" },
      reply,
    ]);
    expect(withAttachmentMenu([reply], null, "File")).toEqual([reply]);
    registerAttachmentMenu(root as unknown as Element, null);
    expect(attachmentMenuAt(inner as unknown as Element)).toBeNull();
    vi.unstubAllGlobals();
  });
});
