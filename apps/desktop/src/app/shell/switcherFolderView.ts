import type { SwitcherItem } from "./switcherModel";

/** A view projection only: opening folders never rewrites the strict Dock document. */
export function expandSwitcherFolders(items: readonly SwitcherItem[], open: ReadonlySet<string>): SwitcherItem[] {
  return items.flatMap((item) => item.kind === "group" && open.has(item.folderId) ? [item, ...item.children] : [item]);
}

export function visibleFolderOf(item: SwitcherItem, open: ReadonlySet<string>): string | null {
  const folderId = item.kind === "group" ? item.folderId : item.kind === "space" ? item.folderId : null;
  return folderId !== null && open.has(folderId) ? folderId : null;
}
