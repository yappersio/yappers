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

export function selectedStorageBytes(files: readonly StorageFile[]): number {
  return files.reduce((total, file) => total + file.bytes, 0);
}
