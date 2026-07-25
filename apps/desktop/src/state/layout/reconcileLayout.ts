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
  const acceptedAccountIds = new Set(
    eligibleRefs.flatMap((ref) =>
      ref.kind === "contact" ? [ref.accountId] : [],
    ),
  );
  let messagesChanged = false;
  const canvases = Object.fromEntries(
    Object.entries(document.messages.canvases).map(([canvasId, canvas]) => {
      const next = reconcileCanvas(canvas, acceptedAccountIds);
      messagesChanged ||= next !== canvas;
      return [canvasId, next];
    }),
  );
  const nextMessages = messagesChanged
    ? { ...document.messages, canvases }
    : document.messages;

  if (
    JSON.stringify(nextDock) === JSON.stringify(document.dock) &&
    !messagesChanged
  ) {
    return document;
  }
  return {
    ...document,
    layoutRevision: document.layoutRevision + 1,
    dock: nextDock,
    messages: nextMessages,
  };
}

function reconcileCanvas(
  canvas: CanvasRecord,
  acceptedAccountIds: ReadonlySet<string>,
): CanvasRecord {
  const panels = Object.fromEntries(
    Object.entries(canvas.panels).filter(([, panel]) =>
      acceptedAccountIds.has(panel.source.accountId),
    ),
  );
  if (Object.keys(panels).length === Object.keys(canvas.panels).length) {
    return canvas;
  }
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
