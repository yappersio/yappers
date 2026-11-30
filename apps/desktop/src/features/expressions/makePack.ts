// Make a sticker pack in the app: the same core as the website tool
// (`src/shared/stickerPack/core.mjs`) decides what a picked file becomes, and the finished
// pack goes through the existing import path: every sticker is stored with
// `expressions_store_sticker` (the host's `import_sticker` conversion), then one personal pack
// holds them in order. Export file writes the zip the website tool writes.

import { expressionsDelete, expressionsStoreSticker } from "../../bridge/scopedExpressionsBridge";
import {
  LIMITS,
  exportPack,
  fileName,
  plan,
  rasterizeStill,
  type PackProblem,
} from "../../shared/stickerPack/core.mjs";
import { emojiKeywords } from "./AddStickerDialog";
import { stickerTitle, usePersonalStickers } from "./personalStickerStore";

/** One picture in the pack being made. */
export interface PackDraftSticker {
  key: string;
  bytes: Uint8Array;
  extension: "png" | "gif" | "webp";
  animated: boolean;
  /** The picked file's name without its extension: the file name when no title is given. */
  base: string;
  title: string;
  emoji: string;
}

/** Why a picked file was not added. */
export type PackDraftRefusal = "type" | "apng" | "too_large" | "read" | "full";

let nextKey = 0;

/** The picked file's name without its extension. */
function baseName(name: string): string {
  return name.replace(/\.[^.]+$/u, "");
}

/** Decodes a still picture through an `<img>` on a blob URL (no script runs in an image). */
async function decodeImage(bytes: Uint8Array, type: string): Promise<HTMLImageElement> {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  const url = URL.createObjectURL(new Blob([copy.buffer], { type: type || "image/png" }));
  try {
    const image = new Image();
    image.src = url;
    await image.decode();
    return image;
  } finally {
    URL.revokeObjectURL(url);
  }
}

/**
 * What a picked file becomes: an animated GIF or WebP as it is, anything still redrawn into a
 * 320 px PNG, or a refusal. `count` is how many stickers the pack already holds.
 */
export async function prepareSticker(
  file: { name: string; type: string; size: number; arrayBuffer(): Promise<ArrayBuffer> },
  count: number,
  doc?: Document,
): Promise<PackDraftSticker | { refused: PackDraftRefusal; name: string }> {
  if (count >= LIMITS.stickers) return { refused: "full", name: file.name };
  // The host accepts at most 2 MiB per picture; refuse it before the whole file is read.
  if (file.size > LIMITS.imageBytes) return { refused: "too_large", name: file.name };
  const bytes = new Uint8Array(await file.arrayBuffer());
  const route = plan(bytes);
  if (route.action === "refuse") return { refused: route.code, name: file.name };
  const key = `s${(nextKey += 1)}`;
  if (route.action === "keep") {
    return { key, bytes, extension: route.extension, animated: true, base: baseName(file.name), title: "", emoji: "" };
  }
  try {
    const png = await rasterizeStill(await decodeImage(bytes, file.type), doc ?? document);
    return { key, bytes: png, extension: "png", animated: false, base: baseName(file.name), title: "", emoji: "" };
  } catch {
    return { refused: "read", name: file.name };
  }
}

/** The core's pack input for the drafts, file names derived from titles or the picked names. */
export function packInput(
  name: string,
  author: string,
  license: string,
  coverKey: string,
  drafts: readonly PackDraftSticker[],
) {
  const taken = new Set<string>();
  const files = drafts.map((draft, index) => fileName(draft.title || draft.base, index, draft.extension, taken));
  return {
    title: name,
    author,
    license,
    cover: files[drafts.findIndex((draft) => draft.key === coverKey)] ?? files[0] ?? "",
    stickers: drafts.map((draft, index) => ({
      file: files[index],
      bytes: draft.bytes,
      title: draft.title,
      emoji: emojiKeywords(draft.emoji),
      animated: draft.animated,
    })),
  };
}

/** The problems that stop saving into my stickers: a name and at least one sticker. */
export function saveProblems(name: string, drafts: readonly PackDraftSticker[]): PackProblem[] {
  const problems: PackProblem[] = [];
  if (stickerTitle(name).trim() === "") problems.push({ where: "pack", field: "title", code: "required" });
  if (drafts.length === 0) problems.push({ where: "pack", field: "stickers", code: "empty" });
  return problems;
}

/**
 * Stores every sticker through the host's import pipeline, in order, then makes one personal
 * pack holding them (the cover first). A failure or a cancel leaves no converted file behind.
 */
export async function saveMadePack(
  name: string,
  coverKey: string,
  drafts: readonly PackDraftSticker[],
  onProgress: (done: number) => void,
  signal: AbortSignal,
): Promise<"added" | "cancelled"> {
  const ordered = [...drafts].sort((a, b) => Number(b.key === coverKey) - Number(a.key === coverKey));
  const stored: { sticker: Awaited<ReturnType<typeof expressionsStoreSticker>>; draft: PackDraftSticker }[] = [];
  try {
    for (const [index, draft] of ordered.entries()) {
      if (signal.aborted) return "cancelled";
      stored.push({ sticker: await expressionsStoreSticker(draft.bytes), draft });
      onProgress(index + 1);
    }
    if (signal.aborted) return "cancelled";
    const store = usePersonalStickers.getState();
    const packId = store.createPack(stickerTitle(name));
    for (const { sticker, draft } of stored) {
      usePersonalStickers.getState().add({
        id: sticker.stickerId,
        title: stickerTitle(draft.title),
        width: sticker.width,
        height: sticker.height,
        encodedBytes: sticker.encodedBytes,
        keywords: emojiKeywords(draft.emoji),
      }, packId);
    }
    return "added";
  } finally {
    const held = new Set(usePersonalStickers.getState().document.stickers.map((sticker) => sticker.id));
    for (const { sticker } of stored) {
      if (!held.has(sticker.stickerId)) void expressionsDelete(sticker.stickerId).catch(() => undefined);
    }
  }
}

/** The zip the website tool writes, or the problems that stop it. */
export function exportMadePack(
  name: string,
  author: string,
  license: string,
  coverKey: string,
  drafts: readonly PackDraftSticker[],
) {
  return exportPack(packInput(name, author, license, coverKey, drafts));
}

/** Moves the draft `key` one place up or down. */
export function movedDraft(drafts: readonly PackDraftSticker[], key: string, delta: -1 | 1): PackDraftSticker[] {
  const from = drafts.findIndex((draft) => draft.key === key);
  const to = from + delta;
  if (from < 0 || to < 0 || to >= drafts.length) return [...drafts];
  const next = [...drafts];
  [next[from], next[to]] = [next[to], next[from]];
  return next;
}
