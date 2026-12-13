import { create } from "zustand";

import type { Locale } from "../../i18n/locale";
import { accountStorage, currentSlot } from "../../shared/storage/scopedStorage";
import {
  expressionsDelete,
  stickerPackForget,
  stickerPackPublish,
  stickerPackUnpublish,
} from "../../bridge/scopedExpressionsBridge";

/** The account-scoped personal sticker document: the person's packs (design slice D8). */
export const EXPRESSIONS_STORAGE_KEY = "hub.expressions.v1";

export interface PersonalSticker {
  id: string;
  title: string;
  width: number;
  height: number;
  encodedBytes: number;
  createdAtMs: number;
  /** Emoji the search matches, as the person typed them. */
  keywords: string[];
}

/** The signed catalog a downloaded pack came from; its id+version make updates replace it. */
export interface CatalogPackInfo {
  id: string;
  version: string;
  /** The catalog's title per language, so a locale change keeps the name. */
  title: Record<string, string>;
  author: string;
  license: string;
}

/** One catalog sticker ready to join the document. */
export interface CatalogPackSticker {
  stickerId: string;
  title: string;
  keywords: string[];
  width: number;
  height: number;
  encodedBytes: number;
}

/** One installed catalog pack: what `sticker_catalog_install` answers. */
export interface CatalogPackInstall {
  id: string;
  version: string;
  title: Record<string, string>;
  author: string;
  license: string;
  stickers: CatalogPackSticker[];
}

/** One of the person's own packs: an ordered list of their stickers. */
export interface PersonalPack {
  id: string;
  /** Empty for the pack stickers land in by default, which shows a localized name. */
  title: string;
  /** Whether stickers sent from it may carry a pack reference others can add. */
  public: boolean;
  stickerIds: string[];
  /** The link a pack imported from a link came from. */
  source?: string;
  /** The manifest hash of a public pack copied from its peers, which this device then serves. */
  copiedFrom?: string;
  /** A pack downloaded from the signed catalog. */
  catalog?: CatalogPackInfo;
}

export interface PersonalStickerDocument {
  version: 1;
  /** In the person's order; a sticker may sit in several packs. */
  packs: PersonalPack[];
  stickers: PersonalSticker[];
  /** Personal ids and `space:<roomId>:<messageId>` pack keys. */
  favourites: string[];
}

const EMPTY: PersonalStickerDocument = { version: 1, packs: [], stickers: [], favourites: [] };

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
    typeof sticker.createdAtMs === "number" &&
    Array.isArray(sticker.keywords) &&
    sticker.keywords.every((keyword) => typeof keyword === "string")
  );
}

const CATALOG_PACK_ID = /^[a-z0-9](?:[a-z0-9._-]{0,62}[a-z0-9])?$/u;

function validCatalogPack(value: unknown): value is CatalogPackInfo {
  if (typeof value !== "object" || value === null) return false;
  const catalog = value as Record<string, unknown>;
  if (typeof catalog.id !== "string" || !CATALOG_PACK_ID.test(catalog.id)) return false;
  if (typeof catalog.version !== "string" || catalog.version.length === 0) return false;
  if (typeof catalog.author !== "string" || typeof catalog.license !== "string") return false;
  if (typeof catalog.title !== "object" || catalog.title === null || Array.isArray(catalog.title)) return false;
  const title = catalog.title as Record<string, unknown>;
  return typeof title.en === "string" && Object.values(title).every((text) => typeof text === "string");
}

function validPack(value: unknown): value is PersonalPack {
  if (typeof value !== "object" || value === null) return false;
  const pack = value as Record<string, unknown>;
  return (
    typeof pack.id === "string" &&
    /^[0-9a-f]{32}$/.test(pack.id) &&
    typeof pack.title === "string" &&
    typeof pack.public === "boolean" &&
    Array.isArray(pack.stickerIds) &&
    pack.stickerIds.every((id) => typeof id === "string") &&
    (pack.source === undefined || typeof pack.source === "string") &&
    (pack.copiedFrom === undefined || (typeof pack.copiedFrom === "string" && /^[0-9a-f]{64}$/.test(pack.copiedFrom))) &&
    (pack.catalog === undefined || validCatalogPack(pack.catalog))
  );
}

/** A pack the person installed rather than made: from the catalog, a link or a peer's copy. */
function installedPack(pack: PersonalPack): boolean {
  return pack.catalog !== undefined || pack.source !== undefined || pack.copiedFrom !== undefined;
}

/** Reads the document; any other version, a missing pack list or a failed parse starts empty (rule 12). */
export function parsePersonalStickerDocument(raw: string | null): PersonalStickerDocument {
  if (raw === null) return structuredClone(EMPTY);
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return structuredClone(EMPTY);
    const document = parsed as Record<string, unknown>;
    if (document.version !== 1 || !Array.isArray(document.stickers) || !Array.isArray(document.packs)) {
      return structuredClone(EMPTY);
    }
    const stickers = document.stickers.filter(validSticker);
    const known = new Set(stickers.map((sticker) => sticker.id));
    const packs = document.packs.filter(validPack).map((pack) => ({
      ...pack,
      stickerIds: pack.stickerIds.filter((id) => known.has(id)),
    }));
    const favourites = Array.isArray(document.favourites)
      ? document.favourites.filter((value): value is string => typeof value === "string")
      : [];
    return { version: 1, packs, stickers, favourites };
  } catch {
    return structuredClone(EMPTY);
  }
}

export function readPersonalStickers(): PersonalStickerDocument {
  let raw: string | null = null;
  try {
    raw = accountStorage.getItem(EXPRESSIONS_STORAGE_KEY);
  } catch {
    return structuredClone(EMPTY);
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

/** A fresh random pack id: 16 bytes in lowercase hex. */
export function newPackId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** A pack's shown name: a catalog pack follows the current locale; a personal one keeps its title. */
export function packDisplayTitle(pack: PersonalPack, locale: Locale, fallback: string): string {
  if (pack.catalog !== undefined) {
    return pack.catalog.title[locale] ?? pack.catalog.title.en ?? (pack.title === "" ? fallback : pack.title);
  }
  return pack.title === "" ? fallback : pack.title;
}

/** The stickers of `pack`, in its order. */
export function packStickers(document: PersonalStickerDocument, pack: PersonalPack): PersonalSticker[] {
  const byId = new Map(document.stickers.map((sticker) => [sticker.id, sticker]));
  return pack.stickerIds.flatMap((id) => {
    const sticker = byId.get(id);
    return sticker === undefined ? [] : [sticker];
  });
}

/** Moves `id` one place up (`-1`) or down (`1`) in `list`; the ends stay put. */
export function moved<T extends { id: string }>(list: readonly T[], id: string, delta: -1 | 1): T[] {
  const from = list.findIndex((entry) => entry.id === id);
  const to = from + delta;
  if (from < 0 || to < 0 || to >= list.length) return [...list];
  const next = [...list];
  const [entry] = next.splice(from, 1);
  next.splice(to, 0, entry);
  return next;
}

/** What a public pack's manifest is signed over: its title and its stickers' ids, titles and emoji. */
function publishedShape(document: PersonalStickerDocument, pack: PersonalPack): string {
  return JSON.stringify([
    pack.title,
    packStickers(document, pack).map((sticker) => [sticker.id, sticker.title, sticker.keywords]),
  ]);
}

/** How long a public pack waits after its last change before it is signed again. */
export const PUBLISH_DELAY_MS = 1_500;
const publishTimers = new Map<string, ReturnType<typeof setTimeout>>();

// Serialize commands for one pack only. A superseded queued publish must
// recheck privacy even if it was public when the debounce expired.
const publishing = new Map<string, Promise<void>>();
function publishInOrder(id: string, write: () => Promise<unknown>): void {
  const previous = publishing.get(id);
  const pending = (previous ? previous.then(write) : write()).then(() => undefined, () => undefined);
  publishing.set(id, pending);
  void pending.then(() => {
    if (publishing.get(id) === pending) publishing.delete(id);
  });
}

function unpublish(id: string): void {
  clearTimeout(publishTimers.get(id));
  publishTimers.delete(id);
  publishInOrder(id, () => stickerPackUnpublish(id));
}

/** Signs public pack `packId` again once its edits settle, from the document as it is then. */
function schedulePublish(packId: string): void {
  clearTimeout(publishTimers.get(packId));
  const slot = currentSlot();
  publishTimers.set(packId, setTimeout(() => {
    publishTimers.delete(packId);
    publishInOrder(packId, async () => {
      if (currentSlot() !== slot) return;
      const document = usePersonalStickers.getState().document;
      const pack = document.packs.find((entry) => entry.id === packId);
      if (!pack?.public || !pack.stickerIds.length || publishTimers.has(packId)) return;
      await stickerPackPublish(pack.id, pack.title, packStickers(document, pack).map((sticker) => ({
        stickerId: sticker.id,
        title: sticker.title,
        keywords: sticker.keywords.join(""),
      })));
    });
  }, PUBLISH_DELAY_MS));
}

/**
 * Keeps the host's signed manifests in step with the person's public packs:
 * a public pack whose title or stickers changed is published again (a new
 * revision), and one made private or deleted is unpublished, so no later
 * send carries its reference.
 */
export function syncPublishedPacks(previous: PersonalStickerDocument, next: PersonalStickerDocument): void {
  const before = new Map(previous.packs.map((pack) => [pack.id, pack]));
  for (const pack of next.packs) {
    const old = before.get(pack.id);
    if (pack.public && pack.stickerIds.length > 0) {
      if (old?.public === true && publishedShape(previous, old) === publishedShape(next, pack)) continue;
      schedulePublish(pack.id);
    } else if (old?.public === true) {
      unpublish(pack.id);
    }
  }
  const kept = new Set(next.packs.map((pack) => pack.id));
  for (const pack of previous.packs) {
    if (!kept.has(pack.id)) {
      if (pack.public) unpublish(pack.id);
    }
  }
}

interface PersonalStickerState {
  document: PersonalStickerDocument;
  /**
   * Adds a sticker to pack `packId`, or to the first private personal
   * pack, creating one when needed. A sticker already held keeps its data and only
   * joins the pack.
   */
  add(sticker: Omit<PersonalSticker, "createdAtMs" | "keywords"> & { keywords?: string[] }, packId?: string): void;
  /**
   * Removes a sticker from the person's own packs. An installed pack (catalog, linked or copied)
   * keeps it, and its file stays while any pack holds it.
   */
  remove(id: string): void;
  /** Takes a sticker out of one pack; one in no pack any more is removed. */
  removeFromPack(packId: string, stickerId: string): void;
  /** Names a sticker: the title every send of it carries (review M10). */
  rename(id: string, title: string): void;
  setKeywords(id: string, keywords: string[]): void;
  toggleFavourite(key: string): void;
  /** Restore every signed item, keeping any later additions to the pack. */
  installCopy(title: string, hash: string, stickers: PersonalSticker[]): string;
  createPack(title: string, options?: { public?: boolean; source?: string; copiedFrom?: string }): string;
  /**
   * Adds or replaces one downloaded catalog pack. An update keeps its place,
   * swaps its stickers and deletes files no pack holds any more; stickers
   * already sent in chats are untouched.
   */
  upsertCatalogPack(pack: CatalogPackInstall): string;
  renamePack(id: string, title: string): void;
  movePack(id: string, delta: -1 | 1): void;
  setPackPublic(id: string, value: boolean): void;
  /** Deletes a pack; its stickers in no other pack are removed with it. */
  deletePack(id: string): void;
  reload(): void;
}

/** The person's own packs and favourites, kept in the account's own storage. */
export const usePersonalStickers = create<PersonalStickerState>((set, get) => {
  const commit = (next: PersonalStickerDocument) => {
    const previous = get().document;
    writePersonalStickers(next);
    set({ document: next });
    syncPublishedPacks(previous, next);
  };
  /** Drops stickers no pack holds any more, deleting their files. */
  const prune = (document: PersonalStickerDocument): PersonalStickerDocument => {
    const held = new Set(document.packs.flatMap((pack) => pack.stickerIds));
    const gone = document.stickers.filter((sticker) => !held.has(sticker.id)).map((sticker) => sticker.id);
    for (const id of gone) {
      void expressionsDelete(id).catch(() => {
        // The file stays; a later delete retries and the list is already right.
      });
    }
    return {
      ...document,
      stickers: document.stickers.filter((sticker) => held.has(sticker.id)),
      favourites: document.favourites.filter((key) => !gone.includes(key)),
    };
  };
  return {
    document: readPersonalStickers(),
    add(sticker, packId) {
      const document = get().document;
      let packs = document.packs;
      let target = packs.find((pack) => pack.id === packId);
      if (target === undefined) {
        target = packs.find((pack) => !pack.public && !installedPack(pack));
        if (target === undefined) {
          target = { id: newPackId(), title: "", public: false, stickerIds: [] };
          packs = [...packs, target];
        }
      }
      const targetId = target.id;
      const stickers = document.stickers.some((entry) => entry.id === sticker.id)
        ? document.stickers
        : [...document.stickers, { ...sticker, keywords: sticker.keywords ?? [], createdAtMs: Date.now() }];
      commit({
        ...document,
        stickers,
        packs: packs.map((pack) =>
          pack.id === targetId && !pack.stickerIds.includes(sticker.id)
            ? { ...pack, stickerIds: [...pack.stickerIds, sticker.id] }
            : pack),
      });
    },
    remove(id) {
      const document = get().document;
      commit(prune({
        ...document,
        packs: document.packs.map((pack) =>
          installedPack(pack) ? pack : { ...pack, stickerIds: pack.stickerIds.filter((entry) => entry !== id) }),
      }));
    },
    removeFromPack(packId, stickerId) {
      const document = get().document;
      commit(prune({
        ...document,
        packs: document.packs.map((pack) =>
          pack.id === packId ? { ...pack, stickerIds: pack.stickerIds.filter((entry) => entry !== stickerId) } : pack),
      }));
    },
    rename(id, title) {
      const document = get().document;
      const named = stickerTitle(title);
      commit({
        ...document,
        stickers: document.stickers.map((entry) => (entry.id === id ? { ...entry, title: named } : entry)),
      });
    },
    setKeywords(id, keywords) {
      const document = get().document;
      commit({
        ...document,
        stickers: document.stickers.map((entry) => (entry.id === id ? { ...entry, keywords: keywords.slice(0, 8) } : entry)),
      });
    },
    toggleFavourite(key) {
      const document = get().document;
      const favourites = document.favourites.includes(key)
        ? document.favourites.filter((entry) => entry !== key)
        : [...document.favourites, key];
      commit({ ...document, favourites });
    },
    installCopy(title, hash, stickers) {
      const document = get().document;
      const previous = document.packs.find((pack) => pack.copiedFrom === hash);
      const id = previous?.id ?? newPackId();
      const held = new Set(document.stickers.map((entry) => entry.id));
      const next = {
        ...document,
        packs: previous ? document.packs.map((pack) => pack.id === id ? {
          ...pack,
          stickerIds: [...new Set([...pack.stickerIds, ...stickers.map((entry) => entry.id)])],
        } : pack) : [...document.packs, {
          id, title: stickerTitle(title), public: false, copiedFrom: hash,
          stickerIds: stickers.map((entry) => entry.id),
        }],
        stickers: [...document.stickers, ...stickers.filter((entry) => !held.has(entry.id))],
      };
      const encoded = JSON.stringify(next);
      accountStorage.setItem(EXPRESSIONS_STORAGE_KEY, encoded);
      if (accountStorage.getItem(EXPRESSIONS_STORAGE_KEY) !== encoded) throw new Error("storage_unavailable");
      set({ document: next });
      return id;
    },
    createPack(title, options) {
      const document = get().document;
      const id = newPackId();
      commit({
        ...document,
        packs: [
          ...document.packs,
          {
            id,
            title: stickerTitle(title),
            public: options?.public ?? false,
            stickerIds: [],
            ...(options?.source === undefined ? {} : { source: options.source }),
            ...(options?.copiedFrom === undefined ? {} : { copiedFrom: options.copiedFrom }),
          },
        ],
      });
      return id;
    },
    upsertCatalogPack(pack) {
      const document = get().document;
      const existing = document.packs.find((entry) => entry.catalog?.id === pack.id);
      const stickerIds = pack.stickers.map((sticker) => sticker.stickerId);
      const held = new Set(document.stickers.map((sticker) => sticker.id));
      const added = pack.stickers
        .filter((sticker) => !held.has(sticker.stickerId))
        .map((sticker) => ({
          id: sticker.stickerId,
          title: stickerTitle(sticker.title),
          width: sticker.width,
          height: sticker.height,
          encodedBytes: sticker.encodedBytes,
          createdAtMs: Date.now(),
          keywords: sticker.keywords.slice(0, 8),
        }));
      const stickers = [...document.stickers, ...added];
      const catalog = {
        id: pack.id,
        version: pack.version,
        title: pack.title,
        author: pack.author,
        license: pack.license,
      };
      if (existing !== undefined) {
        commit(prune({
          ...document,
          stickers,
          packs: document.packs.map((entry) =>
            entry.id === existing.id
              ? { ...entry, title: pack.title.en ?? entry.title, stickerIds, catalog }
              : entry),
        }));
        return existing.id;
      }
      const id = newPackId();
      commit(prune({
        ...document,
        stickers,
        packs: [...document.packs, {
          id,
          title: pack.title.en ?? "",
          public: false,
          stickerIds,
          catalog,
        }],
      }));
      return id;
    },
    renamePack(id, title) {
      const document = get().document;
      commit({ ...document, packs: document.packs.map((pack) => (pack.id === id ? { ...pack, title: stickerTitle(title) } : pack)) });
    },
    movePack(id, delta) {
      const document = get().document;
      commit({ ...document, packs: moved(document.packs, id, delta) });
    },
    setPackPublic(id, value) {
      const document = get().document;
      commit({ ...document, packs: document.packs.map((pack) => (pack.id === id ? { ...pack, public: value } : pack)) });
    },
    deletePack(id) {
      const document = get().document;
      const copiedFrom = document.packs.find((pack) => pack.id === id)?.copiedFrom;
      if (copiedFrom !== undefined) void stickerPackForget(copiedFrom).catch(() => undefined);
      commit(prune({ ...document, packs: document.packs.filter((pack) => pack.id !== id) }));
    },
    reload() {
      // Picker and settings read the same account. A timer checks its
      // originating slot and the latest document before it can publish.
      set({ document: readPersonalStickers() });
    },
  };
});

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
