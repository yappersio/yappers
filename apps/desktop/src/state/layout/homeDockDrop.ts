import { dropDockEntity } from "./dockDrop";
import { commitDock } from "./dockMutations";
import { flattenDock } from "./dockOrder";
import { UI_LAYOUT_MAX_ENTITY_REFS } from "./limits";
import type { UiLayoutDocument } from "./schema";

/** Home only reorders beside a Space or appends; it never creates a folder. */
export function dropHomeSpace(document: UiLayoutDocument, spaceId: string, targetId: string | null, side: "before" | "after"): UiLayoutDocument {
  const refs = flattenDock(document.dock);
  const has = (id: string) => refs.some((ref) => ref.kind === "space" && ref.spaceId === id);
  const pinned = (id: string) => document.dock.pinned.some((ref) => ref.kind === "space" && ref.spaceId === id);
  if (targetId === spaceId || (targetId !== null && !has(targetId))) return document;
  if (pinned(spaceId) !== (targetId !== null && pinned(targetId))) return document;
  const source = { kind: "space", spaceId } as const;
  const existing = has(spaceId);
  if (!existing && refs.length >= UI_LAYOUT_MAX_ENTITY_REFS) return document;
  // Seed without committing a revision; the final placement is the one stored mutation.
  const seed = existing ? document : { ...document, dock: { ...document.dock, order: [...document.dock.order, source] } };
  const next = dropDockEntity(seed, source, targetId === null ? { kind: "end" } :
    { kind: "beside", target: { kind: "space", spaceId: targetId }, side });
  return existing ? next : commitDock(document, next.dock);
}
