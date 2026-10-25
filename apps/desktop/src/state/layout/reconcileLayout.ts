import {
  entityRefKey,
  type PersistedEntityRef,
} from "../../shared/entities/EntityRef";
import type {
  DockFolder,
  DockOrderRef,
  UiLayoutDocument,
} from "./schema";
import {
  isBoundedStableId,
  UI_LAYOUT_MAX_ENTITIES,
} from "./schema";

export function reconcileLayoutEligibility(
  document: UiLayoutDocument,
  eligibleRefs: readonly PersistedEntityRef[],
  authoritativeSpaceIds?: readonly string[],
): UiLayoutDocument {
  // The Dock holds Spaces and Space groups only (owner decision D12, amended
  // 2026-09-26): a person or device entry left in a stored document is
  // dropped here. Workspace source eligibility is resolved by its own adapters.
  const effectiveRefs: PersistedEntityRef[] = [];
  const spaceIds =
    authoritativeSpaceIds === undefined
      ? persistedDockSpaceIds(document)
      : authoritativeSpaceIds.filter(isBoundedStableId);
  effectiveRefs.push(
    ...spaceIds.map((spaceId) => ({ kind: "space" as const, spaceId })),
  );
  const eligible = new Map(
    effectiveRefs.map((ref) => [entityRefKey(ref), ref] as const),
  );
  const claimed = new Set<string>();

  const pinned = keepEntities(document.dock.pinned, eligible, claimed);
  const folders: Record<string, DockFolder> = {};
  for (const [folderId, folder] of Object.entries(document.dock.folders)) {
    const next = {
      label: folder.label,
      children: keepEntities(folder.children, eligible, claimed),
    };
    if (next.children.length > 0) {
      folders[folderId] = next;
    }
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

  const missingCapacity = Math.max(
    0,
    UI_LAYOUT_MAX_ENTITIES - order.length,
  );
  const missing = [...eligible.entries()]
    .filter(([key]) => !claimed.has(key))
    .sort(([left], [right]) => left.localeCompare(right))
    .slice(0, missingCapacity)
    .map(([, ref]) => ref);
  const nextDock = {
    ...document.dock,
    pinned,
    order: [...missing, ...order],
    folders,
  };
  if (
    JSON.stringify(nextDock) === JSON.stringify(document.dock)
  ) {
    return document;
  }
  if (document.layoutRevision >= Number.MAX_SAFE_INTEGER) {
    return document;
  }
  return {
    ...document,
    layoutRevision: document.layoutRevision + 1,
    dock: nextDock,
  };
}

function persistedDockSpaceIds(
  document: UiLayoutDocument,
): string[] {
  const ids = new Set<string>();
  const collect = (refs: readonly PersistedEntityRef[]) => {
    for (const ref of refs) {
      if (ref.kind === "space") ids.add(ref.spaceId);
    }
  };
  collect(document.dock.pinned);
  for (const ref of document.dock.order) {
    if (ref.kind === "space") ids.add(ref.spaceId);
  }
  for (const folder of Object.values(document.dock.folders)) {
    collect(folder.children);
  }
  return [...ids];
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
