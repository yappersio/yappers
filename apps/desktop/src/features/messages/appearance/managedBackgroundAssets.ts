import {
  MANAGED_IMAGE_DECODE_TIMEOUT_MS,
  MANAGED_IMAGE_MAX_OUTPUT_BYTES,
  MANAGED_IMAGE_MAX_OUTPUT_DIMENSION,
  MANAGED_IMAGE_MAX_SOURCE_BYTES,
  MANAGED_IMAGE_MAX_SOURCE_DIMENSION,
  MANAGED_IMAGE_MAX_SOURCE_PIXELS,
  MANAGED_IMAGE_MAX_THUMBNAIL_BYTES,
  MANAGED_IMAGE_THUMBNAIL_DIMENSION,
} from "../../../state/layout/limits";
import type { AppearanceBackground } from "../../../state/layout/appearanceSchema";
import type { UiLayoutDocument } from "../../../state/layout/schema";

const DATABASE_NAME = "hub-managed-backgrounds-v1";
const OBJECT_STORE = "assets";
const SUPPORTED_IMAGE_TYPES = new Set([
  "image/jpeg",
  "image/png",
  "image/webp",
]);

export function createManagedImageBackground(
  assetId: string,
): Extract<AppearanceBackground, { kind: "managed-image" }> {
  return {
    kind: "managed-image",
    assetId,
    fit: "cover",
    positionX: 0.5,
    positionY: 0.5,
    dim: 0.35,
    blur: 0,
    tint: "dark",
  };
}

export type ManagedBackgroundImportError =
  | "unsupported-type"
  | "source-too-large"
  | "decode-failed"
  | "decode-timeout"
  | "dimensions-too-large"
  | "output-too-large"
  | "storage-failed";

export interface ManagedBackgroundAsset {
  accountId: string;
  assetId: string;
  contentHash: string;
  mediaType: "image/webp";
  width: number;
  height: number;
  main: Blob;
  thumbnail: Blob;
  createdAt: number;
}

export interface ProcessedManagedBackground {
  mediaType: "image/webp";
  width: number;
  height: number;
  main: Blob;
  thumbnail: Blob;
}

export interface ManagedBackgroundStorage {
  get(
    accountId: string,
    assetId: string,
  ): Promise<ManagedBackgroundAsset | null>;
  put(asset: ManagedBackgroundAsset): Promise<void>;
  list(accountId: string): Promise<ManagedBackgroundAsset[]>;
  delete(accountId: string, assetId: string): Promise<void>;
}

export async function importManagedBackground(
  accountId: string,
  file: File,
  storage: ManagedBackgroundStorage = indexedDbManagedBackgroundStorage,
  process: (
    file: File,
  ) => Promise<ProcessedManagedBackground> = processManagedBackground,
): Promise<
  | { status: "imported" | "duplicate"; asset: ManagedBackgroundAsset }
  | { status: "rejected"; error: ManagedBackgroundImportError }
> {
  if (!SUPPORTED_IMAGE_TYPES.has(file.type)) {
    return { status: "rejected", error: "unsupported-type" };
  }
  if (file.size <= 0 || file.size > MANAGED_IMAGE_MAX_SOURCE_BYTES) {
    return { status: "rejected", error: "source-too-large" };
  }
  let processed: ProcessedManagedBackground;
  try {
    processed = await process(file);
  } catch (error) {
    return {
      status: "rejected",
      error: managedImportError(error),
    };
  }
  if (
    processed.width <= 0 ||
    processed.height <= 0 ||
    processed.width > MANAGED_IMAGE_MAX_OUTPUT_DIMENSION ||
    processed.height > MANAGED_IMAGE_MAX_OUTPUT_DIMENSION ||
    processed.main.size > MANAGED_IMAGE_MAX_OUTPUT_BYTES ||
    processed.thumbnail.size > MANAGED_IMAGE_MAX_THUMBNAIL_BYTES
  ) {
    return { status: "rejected", error: "output-too-large" };
  }
  try {
    const contentHash = await sha256Hex(await processed.main.arrayBuffer());
    const assetId = `asset-${contentHash.slice(0, 48)}`;
    const existing = await storage.get(accountId, assetId);
    if (existing !== null && validStoredAsset(existing, accountId, assetId)) {
      return { status: "duplicate", asset: existing };
    }
    const asset: ManagedBackgroundAsset = {
      accountId,
      assetId,
      contentHash,
      mediaType: "image/webp",
      width: processed.width,
      height: processed.height,
      main: processed.main,
      thumbnail: processed.thumbnail,
      createdAt: Date.now(),
    };
    await storage.put(asset);
    return { status: "imported", asset };
  } catch {
    return { status: "rejected", error: "storage-failed" };
  }
}

export async function processManagedBackground(
  file: File,
): Promise<ProcessedManagedBackground> {
  const bitmap = await decodeBitmap(file);
  try {
    if (
      bitmap.width <= 0 ||
      bitmap.height <= 0 ||
      bitmap.width > MANAGED_IMAGE_MAX_SOURCE_DIMENSION ||
      bitmap.height > MANAGED_IMAGE_MAX_SOURCE_DIMENSION ||
      bitmap.width * bitmap.height > MANAGED_IMAGE_MAX_SOURCE_PIXELS
    ) {
      throw new Error("dimensions-too-large");
    }
    const mainSize = containedSize(
      bitmap.width,
      bitmap.height,
      MANAGED_IMAGE_MAX_OUTPUT_DIMENSION,
    );
    const thumbnailSize = containedSize(
      bitmap.width,
      bitmap.height,
      MANAGED_IMAGE_THUMBNAIL_DIMENSION,
    );
    const main = await renderWebp(bitmap, mainSize, 0.86);
    const thumbnail = await renderWebp(bitmap, thumbnailSize, 0.74);
    if (
      main.size > MANAGED_IMAGE_MAX_OUTPUT_BYTES ||
      thumbnail.size > MANAGED_IMAGE_MAX_THUMBNAIL_BYTES
    ) {
      throw new Error("output-too-large");
    }
    return {
      mediaType: "image/webp",
      width: mainSize.width,
      height: mainSize.height,
      main,
      thumbnail,
    };
  } finally {
    bitmap.close();
  }
}

export async function readManagedBackground(
  accountId: string,
  assetId: string,
  storage: ManagedBackgroundStorage = indexedDbManagedBackgroundStorage,
): Promise<
  | { status: "ready"; asset: ManagedBackgroundAsset }
  | { status: "missing" | "corrupt" }
> {
  try {
    const asset = await storage.get(accountId, assetId);
    if (asset === null) return { status: "missing" };
    return validStoredAsset(asset, accountId, assetId)
      ? { status: "ready", asset }
      : { status: "corrupt" };
  } catch {
    return { status: "corrupt" };
  }
}

export async function deleteManagedBackground(
  accountId: string,
  assetId: string,
  referencedAssetIds: ReadonlySet<string>,
  storage: ManagedBackgroundStorage = indexedDbManagedBackgroundStorage,
): Promise<boolean> {
  if (referencedAssetIds.has(assetId)) return false;
  await storage.delete(accountId, assetId);
  return true;
}

export async function garbageCollectManagedBackgrounds(
  accountId: string,
  referencedAssetIds: ReadonlySet<string>,
  storage: ManagedBackgroundStorage = indexedDbManagedBackgroundStorage,
): Promise<string[]> {
  const deleted: string[] = [];
  for (const asset of await storage.list(accountId)) {
    if (!referencedAssetIds.has(asset.assetId)) {
      await storage.delete(accountId, asset.assetId);
      deleted.push(asset.assetId);
    }
  }
  return deleted;
}

export function collectManagedBackgroundAssetIds(
  document: UiLayoutDocument,
): Set<string> {
  const assetIds = new Set<string>();
  const collect = (background: AppearanceBackground | undefined) => {
    if (background?.kind === "managed-image") {
      assetIds.add(background.assetId);
    }
  };
  collect(document.messages.defaults.appearance.background);
  collect(document.messages.classic.appearance.background);
  for (const canvas of Object.values(document.messages.canvases)) {
    collect(canvas.appearance.background);
    for (const panel of Object.values(canvas.panels)) {
      collect(panel.appearanceOverrides.background);
    }
  }
  return assetIds;
}

export const indexedDbManagedBackgroundStorage: ManagedBackgroundStorage = {
  async get(accountId, assetId) {
    const database = await openDatabase();
    try {
      const transaction = database.transaction(OBJECT_STORE, "readonly");
      const completed = transactionComplete(transaction);
      const asset = await requestResult<ManagedBackgroundAsset | undefined>(
        transaction.objectStore(OBJECT_STORE).get([accountId, assetId]),
      );
      await completed;
      return asset ?? null;
    } finally {
      database.close();
    }
  },
  async put(asset) {
    const database = await openDatabase();
    try {
      const transaction = database.transaction(OBJECT_STORE, "readwrite");
      transaction.objectStore(OBJECT_STORE).put(asset);
      await transactionComplete(transaction);
    } finally {
      database.close();
    }
  },
  async list(accountId) {
    const database = await openDatabase();
    try {
      const transaction = database.transaction(OBJECT_STORE, "readonly");
      const completed = transactionComplete(transaction);
      const request = transaction
        .objectStore(OBJECT_STORE)
        .index("accountId")
        .getAll(accountId);
      const assets = await requestResult<ManagedBackgroundAsset[]>(request);
      await completed;
      return assets;
    } finally {
      database.close();
    }
  },
  async delete(accountId, assetId) {
    const database = await openDatabase();
    try {
      const transaction = database.transaction(OBJECT_STORE, "readwrite");
      transaction.objectStore(OBJECT_STORE).delete([accountId, assetId]);
      await transactionComplete(transaction);
    } finally {
      database.close();
    }
  },
};

async function decodeBitmap(file: File): Promise<ImageBitmap> {
  let settled = false;
  let timeoutId = 0;
  const pending = createImageBitmap(file, { imageOrientation: "from-image" });
  const timeout = new Promise<never>((_, reject) => {
    timeoutId = window.setTimeout(() => {
      if (!settled) reject(new Error("decode-timeout"));
    }, MANAGED_IMAGE_DECODE_TIMEOUT_MS);
  });
  try {
    const bitmap = await Promise.race([pending, timeout]);
    settled = true;
    return bitmap;
  } catch (error) {
    pending.then((bitmap) => bitmap.close()).catch(() => undefined);
    throw error instanceof Error && error.message === "decode-timeout"
      ? error
      : new Error("decode-failed");
  } finally {
    window.clearTimeout(timeoutId);
  }
}

async function renderWebp(
  bitmap: ImageBitmap,
  size: { width: number; height: number },
  quality: number,
): Promise<Blob> {
  const canvas = document.createElement("canvas");
  canvas.width = size.width;
  canvas.height = size.height;
  try {
    const context = canvas.getContext("2d", { alpha: false });
    if (context === null) throw new Error("decode-failed");
    context.imageSmoothingEnabled = true;
    context.imageSmoothingQuality = "high";
    context.drawImage(bitmap, 0, 0, size.width, size.height);
    const blob = await new Promise<Blob>((resolve, reject) =>
      canvas.toBlob(
        (result) =>
          result === null ? reject(new Error("output-too-large")) : resolve(result),
        "image/webp",
        quality,
      ),
    );
    return blob;
  } finally {
    canvas.width = 0;
    canvas.height = 0;
  }
}

function containedSize(
  width: number,
  height: number,
  maximum: number,
): { width: number; height: number } {
  const scale = Math.min(1, maximum / Math.max(width, height));
  return {
    width: Math.max(1, Math.round(width * scale)),
    height: Math.max(1, Math.round(height * scale)),
  };
}

function validStoredAsset(
  asset: ManagedBackgroundAsset,
  accountId: string,
  assetId: string,
): boolean {
  return (
    asset.accountId === accountId &&
    asset.assetId === assetId &&
    /^asset-[a-f0-9]{48}$/u.test(asset.assetId) &&
    /^[a-f0-9]{64}$/u.test(asset.contentHash) &&
    asset.mediaType === "image/webp" &&
    asset.width > 0 &&
    asset.height > 0 &&
    asset.width <= MANAGED_IMAGE_MAX_OUTPUT_DIMENSION &&
    asset.height <= MANAGED_IMAGE_MAX_OUTPUT_DIMENSION &&
    asset.main instanceof Blob &&
    asset.main.type === "image/webp" &&
    asset.main.size > 0 &&
    asset.main.size <= MANAGED_IMAGE_MAX_OUTPUT_BYTES &&
    asset.thumbnail instanceof Blob &&
    asset.thumbnail.type === "image/webp" &&
    asset.thumbnail.size > 0 &&
    asset.thumbnail.size <= MANAGED_IMAGE_MAX_THUMBNAIL_BYTES
  );
}

function managedImportError(error: unknown): ManagedBackgroundImportError {
  if (error instanceof Error) {
    if (
      error.message === "decode-timeout" ||
      error.message === "dimensions-too-large" ||
      error.message === "output-too-large"
    ) {
      return error.message;
    }
  }
  return "decode-failed";
}

async function sha256Hex(input: ArrayBuffer): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", input);
  return [...new Uint8Array(digest)]
    .map((byte) => byte.toString(16).padStart(2, "0"))
    .join("");
}

function openDatabase(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open(DATABASE_NAME, 1);
    request.onupgradeneeded = () => {
      const database = request.result;
      const store = database.createObjectStore(OBJECT_STORE, {
        keyPath: ["accountId", "assetId"],
      });
      store.createIndex("accountId", "accountId");
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

function requestResult<Result>(request: IDBRequest<Result>): Promise<Result> {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

function transactionComplete(transaction: IDBTransaction): Promise<void> {
  return new Promise((resolve, reject) => {
    transaction.oncomplete = () => resolve();
    transaction.onerror = () => reject(transaction.error);
    transaction.onabort = () => reject(transaction.error);
  });
}
