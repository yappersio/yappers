import {
  entityRefKey,
  type PersistedEntityRef,
} from "../../shared/entities/EntityRef";
import type {
  DockFolder,
  DockOrderRef,
  UiLayoutDocument,
} from "./schema";

export function reconcileLayoutEligibility(
  document: UiLayoutDocument,
  eligibleRefs: readonly PersistedEntityRef[],
): UiLayoutDocument {
  const eligible = new Map(
    eligibleRefs.map((ref) => [entityRefKey(ref), ref] as const),
  );
  const claimed = new Set<string>();

  const pinned = keepEntities(document.dock.pinned, eligible, claimed);
  const folders: Record<string, DockFolder> = {};
  for (const [folderId, folder] of Object.entries(document.dock.folders)) {
    folders[folderId] = {
      label: folder.label,
      children: keepEntities(folder.children, eligible, claimed),
    };
  }

  const seenFolders = new Set<string>();
  const order: DockOrderRef[] = [];
  for (const ref of document.dock.order) {
    if (ref.kind === "folder") {
      if (folders[ref.folderId] !== undefined && !seenFolders.has(ref.folderId)) {
        order.push(ref);
        seenFolders.add(ref.folderId);
      }
      continue;
    }
    const key = entityRefKey(ref);
    const current = eligible.get(key);
    if (current !== undefined && !claimed.has(key)) {
      order.push(current);
      claimed.add(key);
    }
  }

  const missing = [...eligible.entries()]
    .filter(([key]) => !claimed.has(key))
    .sort(([left], [right]) => left.localeCompare(right))
    .map(([, ref]) => ref);
  const nextDock = {
    ...document.dock,
    pinned,
    order: [...missing, ...order],
    folders,
  };

  if (JSON.stringify(nextDock) === JSON.stringify(document.dock)) {
    return document;
  }
  return {
    ...document,
    layoutRevision: document.layoutRevision + 1,
    dock: nextDock,
  };
}

function keepEntities(
  refs: readonly PersistedEntityRef[],
  eligible: ReadonlyMap<string, PersistedEntityRef>,
  claimed: Set<string>,
): PersistedEntityRef[] {
  const kept: PersistedEntityRef[] = [];
  for (const ref of refs) {
    const key = entityRefKey(ref);
    const current = eligible.get(key);
    if (current !== undefined && !claimed.has(key)) {
      kept.push(current);
      claimed.add(key);
    }
  }
  return kept;
}
