// A file's own menu (right-click on a desktop, long press on a phone), in the chat and in the
// viewer: which actions a file offers, pure; the copy of a picture to the clipboard; and the
// registry a message row reads so its menu opens with the file's actions first when the pointer
// is on a file.

import type { HubMenuEntry } from "../primitive/menuModel";
import { detectFileKind } from "../../files/fileKind";

/** How a file's menu treats it. */
export type AttachmentMenuKind = "image" | "video" | "audio" | "file" | "sticker";

/** One action of a file's menu, in the order the menu lists them. */
export type AttachmentMenuAction = "copy-image" | "save-as" | "open-system" | "save-sticker" | "forward";

/** The menu kind of a file by its name and claimed type; a sticker message's file is a sticker. */
export function attachmentMenuKind(fileName: string, mediaType: string, sticker = false): AttachmentMenuKind {
  if (sticker) return "sticker";
  const kind = detectFileKind(fileName, mediaType).kind;
  return kind === "image" || kind === "video" || kind === "audio" ? kind : "file";
}

/** What this device can do with a file now. */
export interface AttachmentMenuAbilities {
  /** The plaintext is on this device (its own upload or a download). */
  available: boolean;
  /** The owner offers Save (a file a newcomer's hold keeps back offers none). */
  canSave: boolean;
  /** An open-with-another-app path exists here (the phone's system handoff). */
  canOpenSystem: boolean;
  /** The clipboard takes pictures here. */
  canCopyImage: boolean;
  /** The file may be forwarded (its message is forwardable). */
  canForward: boolean;
  /** A sticker can be kept among the reader's own stickers. */
  canSaveSticker: boolean;
}

/**
 * The actions a file's menu offers, in order. A picture: Copy image, Save as…, Open with another
 * app, Forward. Video, audio and other files: Save as…, Open with another app, Forward. A sticker:
 * Add to my stickers, Forward. Copy, Save and Open need the file on this device; a file not
 * downloaded yet still offers Forward, which downloads it first.
 */
export function attachmentMenuActions(kind: AttachmentMenuKind, abilities: AttachmentMenuAbilities): AttachmentMenuAction[] {
  const actions: AttachmentMenuAction[] = [];
  if (kind === "sticker") {
    if (abilities.canSaveSticker) actions.push("save-sticker");
  } else {
    if (kind === "image" && abilities.available && abilities.canCopyImage) actions.push("copy-image");
    if (abilities.available && abilities.canSave) actions.push("save-as");
    if (abilities.available && abilities.canOpenSystem) actions.push("open-system");
  }
  if (abilities.canForward) actions.push("forward");
  return actions;
}

/** Whether this webview's clipboard takes a picture (`ClipboardItem` with `image/png`). */
export function clipboardTakesImages(): boolean {
  return typeof ClipboardItem !== "undefined" && typeof navigator !== "undefined"
    && typeof navigator.clipboard?.write === "function";
}

/** `bytes`, a picture, drawn once and encoded as PNG: no metadata of the file travels. */
async function pngOf(bytes: ArrayBuffer): Promise<Blob> {
  const bitmap = await createImageBitmap(new Blob([bytes]));
  try {
    const canvas = document.createElement("canvas");
    canvas.width = bitmap.width;
    canvas.height = bitmap.height;
    const context = canvas.getContext("2d");
    if (context === null) throw new Error("canvas_unavailable");
    context.drawImage(bitmap, 0, 0);
    return await new Promise<Blob>((resolve, reject) =>
      canvas.toBlob((blob) => (blob === null ? reject(new Error("encode_failed")) : resolve(blob)), "image/png"));
  } finally {
    bitmap.close();
  }
}

/**
 * Copies a picture to the clipboard as PNG, the one picture type every clipboard takes, from the
 * bytes `load` reads (the viewer's clean copy). The clipboard write starts at once, inside the
 * click that asked for it, and takes the picture when it is ready.
 */
export function copyImageToClipboard(load: () => Promise<ArrayBuffer>): Promise<void> {
  return navigator.clipboard.write([new ClipboardItem({ "image/png": load().then(pngOf) })]);
}

/** The attribute a file's root carries so a message row finds its menu. */
export const ATTACHMENT_MENU_ATTRIBUTE = "data-attachment-menu";

const menus = new WeakMap<Element, () => HubMenuEntry[]>();

/** Registers (or, with `null`, drops) the menu of the file whose root is `element`. */
export function registerAttachmentMenu(element: Element, entries: (() => HubMenuEntry[]) | null): void {
  if (entries === null) menus.delete(element);
  else menus.set(element, entries);
}

/** The menu of the file the pointer is on (`target` inside a registered file root), if any. */
export function attachmentMenuAt(target: EventTarget | null): HubMenuEntry[] | null {
  if (!(target instanceof Element)) return null;
  const root = target.closest(`[${ATTACHMENT_MENU_ATTRIBUTE}]`);
  const entries = root === null ? undefined : menus.get(root);
  if (entries === undefined) return null;
  const built = entries();
  return built.length === 0 ? null : built;
}

/**
 * A message's menu with the file's actions first, under the file's own group, when the pointer
 * is on a file: one menu, so the message's actions (reply, react…) stay a right-click away.
 */
export function withAttachmentMenu(items: readonly HubMenuEntry[], file: HubMenuEntry[] | null, label: string): HubMenuEntry[] {
  if (file === null) return [...items];
  return [
    { kind: "group", id: "attachment", label, items: file },
    ...(items.length === 0 ? [] : [{ kind: "separator" as const, id: "attachment-end" }]),
    ...items,
  ];
}
