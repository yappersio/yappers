import { UNLIMITED_CACHE_BYTES } from "./contentPolicyModel";
// Pure ordering for the Storage screen: the same filters and sort the screen
// uses, kept out of React so a test can pin the browser's behaviour.

import type { StorageFile, StorageKind } from "../../bridge/storageBridge";

export type StorageSort = "date" | "size" | "name";

export function filterStorageFiles(
  files: readonly StorageFile[],
  kind: StorageKind | "all",
  scope: string,
  sort: StorageSort,
  localeTag: string,
): StorageFile[] {
  const rows = files.filter((file) =>
    (kind === "all" || file.kind === kind) &&
    (scope === "all" || file.scopeKey === scope));
  rows.sort((left, right) => {
    if (sort === "size") return right.bytes - left.bytes || left.name.localeCompare(right.name, localeTag);
    if (sort === "name") return left.name.localeCompare(right.name, localeTag);
    return right.dateMs - left.dateMs || left.name.localeCompare(right.name, localeTag);
  });
  return rows;
}

export function cacheUsage(content: { maxDiskBytes: number; ciphertextBytes: number } | null) {
  if (!content) return null;
  const { maxDiskBytes: limit, ciphertextBytes: used } = content;
  if (limit === 0) return { kind: "disabled", used } as const;
  if (limit === UNLIMITED_CACHE_BYTES) return { kind: "unlimited", used } as const;
  return { kind: "limited", used, limit, fraction: Math.min(1, used / limit) } as const;
}

export function selectedStorageBytes(files: readonly StorageFile[]): number {
  return files.reduce((total, file) => total + file.bytes, 0);
}

const MIB = 1024 * 1024;
const GIB = 1024 * MIB;

/** The sizes the "shrink to" prune offers, largest (least removed) first. */
export const STORAGE_TARGET_SIZES = [20 * GIB, 5 * GIB, GIB, 256 * MIB, 100 * MIB, 50 * MIB, 10 * MIB] as const;

/** The size targets that would remove something: those under what a prune may remove now. */
export function storageTargetChoices(prunableBytes: number): number[] {
  return STORAGE_TARGET_SIZES.filter((bytes) => bytes < prunableBytes);
}
