import {
  entityRefKey,
  type PersistedEntityRef,
} from "../../shared/entities/EntityRef";
import type {
  CanvasLayoutNode,
  CanvasRecord,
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
  const effectiveRefs: PersistedEntityRef[] = eligibleRefs.filter(
    (ref) => ref.kind !== "space",
  );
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
  const acceptedAccountIds = new Set(
    eligibleRefs.flatMap((ref) =>
      ref.kind === "contact" ? [ref.accountId] : [],
    ),
  );
  const eligibleSpaceIds =
    authoritativeSpaceIds === undefined ? null : new Set(spaceIds);
  let messagesChanged = false;
  const canvases = Object.fromEntries(
    Object.entries(document.messages.canvases).map(([canvasId, canvas]) => {
      const next = reconcileCanvas(canvas, acceptedAccountIds, eligibleSpaceIds);
      messagesChanged ||= next !== canvas;
      return [canvasId, next];
    }),
  );
  const nextMessages = messagesChanged
    ? { ...document.messages, canvases }
    : document.messages;
  const recentChannels =
    eligibleSpaceIds === null
      ? document.spaces.recentChannels
      : document.spaces.recentChannels.filter((entry) =>
          eligibleSpaceIds.has(entry.spaceId),
        );
  const spacesChanged =
    recentChannels.length !== document.spaces.recentChannels.length;
  const nextSpaces = spacesChanged
    ? { recentChannels }
    : document.spaces;

  if (
    JSON.stringify(nextDock) === JSON.stringify(document.dock) &&
    !messagesChanged &&
    !spacesChanged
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
    messages: nextMessages,
    spaces: nextSpaces,
  };
}

export function reconcileSpaceChannelEligibility(
  document: UiLayoutDocument,
  spaceId: string,
  eligibleChannelIds: ReadonlySet<string>,
): UiLayoutDocument {
  if (
    !isBoundedStableId(spaceId) ||
    [...eligibleChannelIds].some((channelId) => !isBoundedStableId(channelId))
  ) {
    return document;
  }
  let canvasesChanged = false;
  const canvases = Object.fromEntries(
    Object.entries(document.messages.canvases).map(([canvasId, canvas]) => {
      const panels = Object.fromEntries(
        Object.entries(canvas.panels).filter(([, panel]) => {
          const keep =
            panel.kind !== "space-channel" ||
            panel.source.spaceId !== spaceId ||
            eligibleChannelIds.has(panel.source.channelId);
          canvasesChanged ||= !keep;
          return keep;
        }),
      );
      return [
        canvasId,
        Object.keys(panels).length === Object.keys(canvas.panels).length
          ? canvas
          : reconcileCanvasPanels(canvas, panels),
      ];
    }),
  );
  const recentChannels = document.spaces.recentChannels.filter(
    (entry) =>
      entry.spaceId !== spaceId || eligibleChannelIds.has(entry.channelId),
  );
  const spacesChanged =
    recentChannels.length !== document.spaces.recentChannels.length;
  if (
    (!canvasesChanged && !spacesChanged) ||
    document.layoutRevision >= Number.MAX_SAFE_INTEGER
  ) {
    return document;
  }
  return {
    ...document,
    layoutRevision: document.layoutRevision + 1,
    messages: canvasesChanged
      ? { ...document.messages, canvases }
      : document.messages,
    spaces: spacesChanged ? { recentChannels } : document.spaces,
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

function reconcileCanvas(
  canvas: CanvasRecord,
  acceptedAccountIds: ReadonlySet<string>,
  eligibleSpaceIds: ReadonlySet<string> | null,
): CanvasRecord {
  const panels = Object.fromEntries(
    Object.entries(canvas.panels).filter(([, panel]) => {
      switch (panel.kind) {
        case "private-conversation":
          return acceptedAccountIds.has(panel.source.accountId);
        case "space-channel":
          return eligibleSpaceIds === null || eligibleSpaceIds.has(panel.source.spaceId);
      }
    }),
  );
  if (Object.keys(panels).length === Object.keys(canvas.panels).length) {
    return canvas;
  }
  return reconcileCanvasPanels(canvas, panels);
}

function reconcileCanvasPanels(
  canvas: CanvasRecord,
  panels: CanvasRecord["panels"],
): CanvasRecord {
  const root = normalizeNode(canvas.root, panels, new Set());
  return {
    ...canvas,
    panels,
    root,
    focusedPanelId:
      canvas.focusedPanelId !== null &&
      panels[canvas.focusedPanelId] !== undefined
        ? canvas.focusedPanelId
        : firstPanelId(root),
  };
}

function normalizeNode(
  node: CanvasLayoutNode | null,
  panels: CanvasRecord["panels"],
  seen: Set<string>,
): CanvasLayoutNode | null {
  if (node === null) return null;
  if (node.type === "panel") {
    if (panels[node.instanceId] === undefined || seen.has(node.instanceId)) {
      return null;
    }
    seen.add(node.instanceId);
    return node;
  }
  const children: CanvasLayoutNode[] = [];
  const weights: number[] = [];
  node.children.forEach((child, index) => {
    const normalized = normalizeNode(child, panels, seen);
    if (normalized === null) return;
    const parentWeight = node.weights[index] ?? 1;
    if (normalized.type === "axis" && normalized.axis === node.axis) {
      normalized.children.forEach((nested, nestedIndex) => {
        children.push(nested);
        weights.push(
          parentWeight * (normalized.weights[nestedIndex] ?? 1),
        );
      });
    } else {
      children.push(normalized);
      weights.push(parentWeight);
    }
  });
  if (children.length === 0) return null;
  if (children.length === 1) return children[0];
  const total = weights.reduce((sum, weight) => sum + weight, 0);
  return {
    type: "axis",
    axis: node.axis,
    children,
    weights: weights.map((weight) => weight / total),
  };
}

function firstPanelId(node: CanvasLayoutNode | null): string | null {
  return node === null
    ? null
    : node.type === "panel"
      ? node.instanceId
      : firstPanelId(node.children[0]);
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
