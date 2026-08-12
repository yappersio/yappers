import {
  entityRefKey,
  sameEntityRef,
  type PersistedEntityRef,
} from "../../shared/entities/EntityRef";
import type { DockFolder, UiLayoutDocument } from "./schema";

export type DockMoveDirection = "up" | "down";
export const DOCK_FOLDER_LABEL_MAX = 64;

export function normalizeDockFolderLabel(label: string): string | null {
  const normalized = label.trim().slice(0, DOCK_FOLDER_LABEL_MAX);
  return normalized.length === 0 || /[\u0000-\u001f\u007f]/u.test(normalized)
    ? null
    : normalized;
}

export function pinDockEntity(
  document: UiLayoutDocument,
  ref: PersistedEntityRef,
): UiLayoutDocument {
  const dock = removeEntity(document, ref);
  return commitDock(document, {
    ...dock,
    pinned: [ref, ...dock.pinned],
  });
}

export function unpinDockEntity(
  document: UiLayoutDocument,
  ref: PersistedEntityRef,
): UiLayoutDocument {
  if (
    !document.dock.pinned.some((candidate) => sameEntityRef(candidate, ref))
  ) {
    return document;
  }
  const dock = removeEntity(document, ref);
  return commitDock(document, {
    ...dock,
    order: [ref, ...dock.order],
  });
}

export function moveDockEntity(
  document: UiLayoutDocument,
  ref: PersistedEntityRef,
  direction: DockMoveDirection,
): UiLayoutDocument {
  const pinnedIndex = document.dock.pinned.findIndex((candidate) =>
    sameEntityRef(candidate, ref),
  );
  if (pinnedIndex >= 0) {
    const pinned = swap(document.dock.pinned, pinnedIndex, direction);
    return pinned === null
      ? document
      : commitDock(document, { ...document.dock, pinned });
  }
  const orderIndex = document.dock.order.findIndex(
    (candidate) =>
      candidate.kind !== "folder" && sameEntityRef(candidate, ref),
  );
  if (orderIndex < 0) return document;
  const order = swap(document.dock.order, orderIndex, direction);
  return order === null
    ? document
    : commitDock(document, { ...document.dock, order });
}

export function reorderDockEntity(
  document: UiLayoutDocument,
  source: PersistedEntityRef,
  target: PersistedEntityRef,
): UiLayoutDocument {
  if (sameEntityRef(source, target)) return document;
  const pinned = reorderBefore(document.dock.pinned, source, target);
  if (pinned !== null) {
    return commitDock(document, { ...document.dock, pinned });
  }
  const sourceIndex = document.dock.order.findIndex(
    (candidate) =>
      candidate.kind !== "folder" && sameEntityRef(candidate, source),
  );
  const targetIndex = document.dock.order.findIndex(
    (candidate) =>
      candidate.kind !== "folder" && sameEntityRef(candidate, target),
  );
  if (sourceIndex < 0 || targetIndex < 0) return document;
  const order = [...document.dock.order];
  const [item] = order.splice(sourceIndex, 1);
  const insertion = order.findIndex(
    (candidate) =>
      candidate.kind !== "folder" && sameEntityRef(candidate, target),
  );
  if (item === undefined || insertion < 0) return document;
  order.splice(insertion, 0, item);
  return commitDock(document, { ...document.dock, order });
}

export function createDockFolder(
  document: UiLayoutDocument,
  folderId: string,
  label: string,
): UiLayoutDocument {
  if (document.dock.folders[folderId] !== undefined) return document;
  return commitDock(document, {
    ...document.dock,
    order: [{ kind: "folder", folderId }, ...document.dock.order],
    folders: {
      ...document.dock.folders,
      [folderId]: { label, children: [] },
    },
  });
}

export function renameDockFolder(
  document: UiLayoutDocument,
  folderId: string,
  label: string,
): UiLayoutDocument {
  const folder = document.dock.folders[folderId];
  const normalized = normalizeDockFolderLabel(label);
  if (
    folder === undefined ||
    normalized === null ||
    normalized === folder.label
  ) {
    return document;
  }
  return commitDock(document, {
    ...document.dock,
    folders: {
      ...document.dock.folders,
      [folderId]: { ...folder, label: normalized },
    },
  });
}

export function moveDockEntityToFolder(
  document: UiLayoutDocument,
  ref: PersistedEntityRef,
  folderId: string,
): UiLayoutDocument {
  const target = document.dock.folders[folderId];
  if (target === undefined) return document;
  const dock = removeEntity(document, ref, folderId);
  return commitDock(document, {
    ...dock,
    folders: {
      ...dock.folders,
      [folderId]: {
        ...target,
        children: [ref, ...dock.folders[folderId].children],
      },
    },
  });
}

export function removeDockEntityFromFolder(
  document: UiLayoutDocument,
  ref: PersistedEntityRef,
): UiLayoutDocument {
  const isFoldered = Object.values(document.dock.folders).some((folder) =>
    folder.children.some((candidate) => sameEntityRef(candidate, ref)),
  );
  if (!isFoldered) return document;
  const dock = removeEntity(document, ref);
  return commitDock(document, {
    ...dock,
    order: [ref, ...dock.order],
  });
}

export function nextDockFolderId(document: UiLayoutDocument): string {
  let sequence = document.layoutRevision + 1;
  while (document.dock.folders[`folder-${sequence}`] !== undefined) {
    sequence += 1;
  }
  return `folder-${sequence}`;
}

function removeEntity(
  document: UiLayoutDocument,
  ref: PersistedEntityRef,
  preservedFolderId?: string,
): UiLayoutDocument["dock"] {
  const key = entityRefKey(ref);
  const folders: Record<string, DockFolder> = {};
  for (const [folderId, folder] of Object.entries(document.dock.folders)) {
    const next = {
      ...folder,
      children: folder.children.filter(
        (candidate) => entityRefKey(candidate) !== key,
      ),
    };
    if (next.children.length > 0 || folderId === preservedFolderId) {
      folders[folderId] = next;
    }
  }
  const validFolders = new Set(Object.keys(folders));
  return {
    ...document.dock,
    pinned: document.dock.pinned.filter(
      (candidate) => entityRefKey(candidate) !== key,
    ),
    order: document.dock.order.filter(
      (candidate) =>
        candidate.kind === "folder"
          ? validFolders.has(candidate.folderId)
          : entityRefKey(candidate) !== key,
    ),
    folders,
  };
}

function swap<T>(
  items: readonly T[],
  index: number,
  direction: DockMoveDirection,
): T[] | null {
  const target = direction === "up" ? index - 1 : index + 1;
  if (target < 0 || target >= items.length) return null;
  const next = [...items];
  [next[index], next[target]] = [next[target], next[index]];
  return next;
}

function reorderBefore(
  items: readonly PersistedEntityRef[],
  source: PersistedEntityRef,
  target: PersistedEntityRef,
): PersistedEntityRef[] | null {
  const sourceIndex = items.findIndex((item) => sameEntityRef(item, source));
  const targetIndex = items.findIndex((item) => sameEntityRef(item, target));
  if (sourceIndex < 0 || targetIndex < 0) return null;
  const next = [...items];
  const [item] = next.splice(sourceIndex, 1);
  const insertion = next.findIndex((candidate) => sameEntityRef(candidate, target));
  if (item === undefined || insertion < 0) return null;
  next.splice(insertion, 0, item);
  return next;
}

function commitDock(
  document: UiLayoutDocument,
  dock: UiLayoutDocument["dock"],
): UiLayoutDocument {
  if (JSON.stringify(dock) === JSON.stringify(document.dock)) return document;
  return {
    ...document,
    layoutRevision: document.layoutRevision + 1,
    dock,
  };
}
