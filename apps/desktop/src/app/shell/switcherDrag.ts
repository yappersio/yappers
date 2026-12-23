// What a switcher drag means where it ends (decision 2026-10-03; Discord's conventions). Pure: the
// item under the pointer and where on it the pointer is decide the Dock drop.
//   - Over the middle of a Space outside any folder: a new folder of the two.
//   - Over the middle of a folder: into it, at its end.
//   - Over the leading or trailing part of any item: before or after it, in its list (an open
//     folder's Space keeps the dragged Space inside that folder).
//   - Over the strip but no item, or over create and join: the end of the Dock.
// A folder moves only among the top-level items.

import type { DockDragSource, DockDrop } from "../../state/layout/dockDrop";
import type { SwitcherItem } from "./switcherModel";

export type DropZone = "before" | "onto" | "after";

/** The part of `rect` the point is over, along the strip: its first, middle or last part. */
export function dropZoneAt(rect: DOMRect, point: { x: number; y: number }, vertical: boolean): DropZone {
  const position = vertical ? (point.y - rect.top) / Math.max(1, rect.height) : (point.x - rect.left) / Math.max(1, rect.width);
  if (position < 0.25) return "before";
  if (position > 0.75) return "after";
  return "onto";
}

/** What a dragged item stands for in the Dock document; `null` when it cannot be dragged. */
export function dragSourceOf(item: SwitcherItem): DockDragSource | null {
  if (item.kind === "group") return { kind: "folder", folderId: item.folderId };
  if (item.kind === "space" && item.docked && item.syncing === null) return item.ref;
  return null;
}

/** The drop for `source` released over `target` (`null`: over the strip but no item). */
export function switcherDrop(
  source: SwitcherItem,
  target: SwitcherItem | null,
  zone: DropZone,
  newFolder: { folderId: string; label: string },
): DockDrop | null {
  if (dragSourceOf(source) === null || target?.id === source.id) return null;
  if (target === null || target.kind === "create" || target.kind === "join") return { kind: "end" };
  const side = zone === "before" ? "before" : "after";
  if (target.kind === "group") {
    if (zone === "onto" && source.kind === "space") return { kind: "into", folderId: target.folderId };
    return { kind: "beside", target: { kind: "folder", folderId: target.folderId }, side };
  }
  if (target.kind !== "space" || !target.docked || target.syncing !== null) return null;
  if (target.folderId !== null) {
    return source.kind === "group" ? null : { kind: "beside", target: target.ref, side };
  }
  if (zone === "onto" && source.kind === "space" && !source.pinned && !target.pinned) {
    return { kind: "group", target: target.ref, ...newFolder };
  }
  return { kind: "beside", target: target.ref, side };
}
