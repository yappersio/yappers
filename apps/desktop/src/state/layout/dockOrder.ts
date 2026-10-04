import { entityRefKey, type PersistedEntityRef } from "../../shared/entities/EntityRef";
import type { DockLayout } from "./schema";

/** A folder contributes its children where the folder sits, after the pinned section. */
export function flattenDock(dock: DockLayout): PersistedEntityRef[] {
  const seen = new Set<string>();
  return [...dock.pinned, ...dock.order.flatMap((ref) => ref.kind === "folder" ? dock.folders[ref.folderId]?.children ?? [] : [ref])]
    .filter((ref) => { const key = entityRefKey(ref); if (seen.has(key)) return false; seen.add(key); return true; });
}
