import { create } from "zustand";

import { accountStorage } from "../../shared/storage/scopedStorage";
import { expressionsDelete } from "../../bridge/scopedExpressionsBridge";

/** The account-scoped personal sticker document (design slice D8). */
export const EXPRESSIONS_STORAGE_KEY = "hub.expressions.v1";

export interface PersonalSticker {
  id: string;
  title: string;
  width: number;
  height: number;
  encodedBytes: number;
  createdAtMs: number;
}

export interface PersonalStickerDocument {
  version: 1;
  stickers: PersonalSticker[];
  /** Personal ids and `space:<roomId>:<messageId>` pack keys. */
  favourites: string[];
}

const EMPTY: PersonalStickerDocument = { version: 1, stickers: [], favourites: [] };

function validSticker(value: unknown): value is PersonalSticker {
  if (typeof value !== "object" || value === null) return false;
  const sticker = value as Record<string, unknown>;
  return (
    typeof sticker.id === "string" &&
    /^[0-9a-f]{64}$/.test(sticker.id) &&
    typeof sticker.title === "string" &&
    typeof sticker.width === "number" &&
    typeof sticker.height === "number" &&
    typeof sticker.encodedBytes === "number" &&
    typeof sticker.createdAtMs === "number"
  );
}

/** Reads the document; any other version or a failed parse starts empty (rule 12). */
export function parsePersonalStickerDocument(raw: string | null): PersonalStickerDocument {
  if (raw === null) return { ...EMPTY };
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return { ...EMPTY };
    const document = parsed as Record<string, unknown>;
    if (document.version !== 1 || !Array.isArray(document.stickers)) return { ...EMPTY };
    const stickers = document.stickers.filter(validSticker);
    const favourites = Array.isArray(document.favourites)
      ? document.favourites.filter((value): value is string => typeof value === "string")
      : [];
    return { version: 1, stickers, favourites };
  } catch {
    return { ...EMPTY };
  }
}

export function readPersonalStickers(): PersonalStickerDocument {
  let raw: string | null = null;
  try {
    raw = accountStorage.getItem(EXPRESSIONS_STORAGE_KEY);
  } catch {
    return { ...EMPTY };
  }
  return parsePersonalStickerDocument(raw);
}

function writePersonalStickers(document: PersonalStickerDocument): void {
  try {
    accountStorage.setItem(EXPRESSIONS_STORAGE_KEY, JSON.stringify(document));
  } catch {
    // A full or blocked store leaves the current session's list usable.
  }
}

interface PersonalStickerState {
  document: PersonalStickerDocument;
  add(sticker: Omit<PersonalSticker, "createdAtMs">): void;
  remove(id: string): void;
  /** Names a sticker: the title every send of it carries (review M10). */
  rename(id: string, title: string): void;
  toggleFavourite(key: string): void;
  reload(): void;
}

/** The personal pack and favourites, kept in the account's own storage. */
export const usePersonalStickers = create<PersonalStickerState>((set, get) => ({
  document: readPersonalStickers(),
  add(sticker) {
    const document = get().document;
    if (document.stickers.some((entry) => entry.id === sticker.id)) return;
    const next: PersonalStickerDocument = {
      ...document,
      stickers: [
        ...document.stickers,
        { ...sticker, createdAtMs: Date.now() },
      ],
    };
    writePersonalStickers(next);
    set({ document: next });
  },
  remove(id) {
    const document = get().document;
    const next: PersonalStickerDocument = {
      ...document,
      stickers: document.stickers.filter((entry) => entry.id !== id),
      favourites: document.favourites.filter((key) => key !== id),
    };
    writePersonalStickers(next);
    set({ document: next });
    void expressionsDelete(id).catch(() => {
      // The file stays; a later delete retries and the list is already right.
    });
  },
  rename(id, title) {
    const document = get().document;
    const named = stickerTitle(title);
    const next: PersonalStickerDocument = {
      ...document,
      stickers: document.stickers.map((entry) =>
        entry.id === id ? { ...entry, title: named } : entry,
      ),
    };
    writePersonalStickers(next);
    set({ document: next });
  },
  toggleFavourite(key) {
    const document = get().document;
    const favourites = document.favourites.includes(key)
      ? document.favourites.filter((entry) => entry !== key)
      : [...document.favourites, key];
    const next = { ...document, favourites };
    writePersonalStickers(next);
    set({ document: next });
  },
  reload() {
    set({ document: readPersonalStickers() });
  },
}));

/** A sticker title's byte bound, as the wire's `STICKER_TITLE_BYTES`. */
export const STICKER_TITLE_BYTES = 64;

/** `title` cut to whole characters within the wire's byte bound (a field edits it live, so it keeps its spaces). */
export function stickerTitle(title: string): string {
  const encoder = new TextEncoder();
  let kept = "";
  for (const character of title) {
    if (encoder.encode(kept + character).length > STICKER_TITLE_BYTES) break;
    kept += character;
  }
  return kept;
}

/** The key a Space pack item's favourite uses. */
export function spaceStickerKey(spaceId: string, messageId: string): string {
  return `space:${spaceId}:${messageId}`;
}
