// Where a dragged Dock item lands (the switcher's drag and drop, decision 2026-10-03; Discord's
// conventions): beside another item, into a folder, onto a Space to make a folder of the two, or
// at the end of the Dock. One mutation of the same Dock document the menu actions edit: no new
// fields, the pinned / order / folders shape stays as it is.

import { entityRefKey, type PersistedEntityRef } from "../../shared/entities/EntityRef";
import { commitDock, removeEntity } from "./dockMutations";
import { UI_LAYOUT_MAX_FOLDERS } from "./limits";
import type { DockOrderRef, UiLayoutDocument } from "./schema";

/** What is dragged: a Space (or another entity) or a whole folder. */
export type DockDragSource = PersistedEntityRef | { kind: "folder"; folderId: string };

export type DockDrop =
  /** Before or after another item, in the list that item is in (pinned, the order or a folder). */
  | { kind: "beside"; target: DockOrderRef; side: "before" | "after" }
  /** At the end of a folder. */
  | { kind: "into"; folderId: string }
  /** Onto a Space outside any folder: a new folder in its place holding it, then the source. */
  | { kind: "group"; target: PersistedEntityRef; folderId: string; label: string }
  /** At the end of the Dock, outside any folder. */
  | { kind: "end" };

function refKey(ref: DockOrderRef): string {
  return ref.kind === "folder" ? `folder:${ref.folderId}` : entityRefKey(ref);
}

/** The list `ref` sits in: "pinned", "order" or a folder id; `null` when it is not in the Dock. */
function containerOf(dock: UiLayoutDocument["dock"], ref: DockOrderRef): string | null {
  const key = refKey(ref);
  if (ref.kind !== "folder" && dock.pinned.some((item) => entityRefKey(item) === key)) return "pinned";
  if (dock.order.some((item) => refKey(item) === key)) return "order";
  if (ref.kind === "folder") return null;
  for (const [folderId, folder] of Object.entries(dock.folders)) {
    if (folder.children.some((item) => entityRefKey(item) === key)) return `folder:${folderId}`;
  }
  return null;
}

function insertAt<T>(items: readonly T[], index: number, item: T): T[] {
  const next = [...items];
  next.splice(Math.max(0, Math.min(index, next.length)), 0, item);
  return next;
}

/** The document with `source` dropped as `drop` says; the same document when the drop is not valid. */
export function dropDockEntity(document: UiLayoutDocument, source: DockDragSource, drop: DockDrop): UiLayoutDocument {
  const sourceKey = refKey(source);
  const sourceContainer = containerOf(document.dock, source);
  if (sourceContainer === null) return document;
  // Pinned items stay among the pinned, and nothing else joins them there: pinning is the menu's.
  const pinnedDrop = drop.kind === "beside" && containerOf(document.dock, drop.target) === "pinned";
  if ((sourceContainer === "pinned") !== pinnedDrop) return document;
  if (drop.kind === "beside" && refKey(drop.target) === sourceKey) return document;
  if (drop.kind === "group" && entityRefKey(drop.target) === sourceKey) return document;

  if (source.kind === "folder") {
    // A folder moves only among the top-level order: it never nests.
    if (drop.kind === "end") {
      const order = document.dock.order.filter((item) => refKey(item) !== sourceKey);
      return commitDock(document, { ...document.dock, order: [...order, source] });
    }
    if (drop.kind !== "beside" || containerOf(document.dock, drop.target) !== "order") return document;
    const order = document.dock.order.filter((item) => refKey(item) !== sourceKey);
    const index = order.findIndex((item) => refKey(item) === refKey(drop.target));
    if (index < 0) return document;
    return commitDock(document, {
      ...document.dock,
      order: insertAt(order, drop.side === "before" ? index : index + 1, source),
    });
  }

  switch (drop.kind) {
    case "end": {
      const dock = removeEntity(document, source);
      return commitDock(document, { ...dock, order: [...dock.order, source] });
    }
    case "into": {
      if (document.dock.folders[drop.folderId] === undefined) return document;
      const dock = removeEntity(document, source, drop.folderId);
      const folder = dock.folders[drop.folderId];
      return commitDock(document, {
        ...dock,
        folders: { ...dock.folders, [drop.folderId]: { ...folder, children: [...folder.children, source] } },
      });
    }
    case "group": {
      if (containerOf(document.dock, drop.target) !== "order") return document;
      if (document.dock.folders[drop.folderId] !== undefined) return document;
      if (Object.keys(document.dock.folders).length >= UI_LAYOUT_MAX_FOLDERS) return document;
      const dock = removeEntity(document, source);
      const index = dock.order.findIndex((item) => refKey(item) === entityRefKey(drop.target));
      if (index < 0) return document;
      const order = [...dock.order];
      order.splice(index, 1, { kind: "folder", folderId: drop.folderId });
      return commitDock(document, {
        ...dock,
        order,
        folders: { ...dock.folders, [drop.folderId]: { label: drop.label, children: [drop.target, source] } },
      });
    }
    case "beside": {
      const container = containerOf(document.dock, drop.target);
      if (container === null) return document;
      // A folder ref only stands in the order; nothing but its own Spaces goes inside it.
      const preserved = container.startsWith("folder:") ? container.slice("folder:".length) : undefined;
      const dock = removeEntity(document, source, preserved);
      const targetKey = refKey(drop.target);
      const offset = drop.side === "before" ? 0 : 1;
      if (container === "pinned") {
        const index = dock.pinned.findIndex((item) => entityRefKey(item) === targetKey);
        if (index < 0) return document;
        return commitDock(document, { ...dock, pinned: insertAt(dock.pinned, index + offset, source) });
      }
      if (container === "order") {
        const index = dock.order.findIndex((item) => refKey(item) === targetKey);
        if (index < 0) return document;
        return commitDock(document, { ...dock, order: insertAt(dock.order, index + offset, source) });
      }
      const folderId = preserved!;
      const folder = dock.folders[folderId];
      if (folder === undefined) return document;
      const index = folder.children.findIndex((item) => entityRefKey(item) === targetKey);
      if (index < 0) return document;
      return commitDock(document, {
        ...dock,
        folders: { ...dock.folders, [folderId]: { ...folder, children: insertAt(folder.children, index + offset, source) } },
      });
    }
  }
}
