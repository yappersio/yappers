import type { DockLayout } from "../../state/layout/schema";
import { flattenDock } from "../../state/layout/dockOrder";

export function orderHomeSpaces<T extends { spaceId: string; name: string }>(spaces: readonly T[], dock: DockLayout | null, locale: string): T[] {
  const byId = new Map(spaces.map((space) => [space.spaceId, space]));
  const ordered: T[] = [];
  for (const ref of dock === null ? [] : flattenDock(dock)) {
    if (ref.kind !== "space") continue;
    const space = byId.get(ref.spaceId);
    if (space !== undefined) { ordered.push(space); byId.delete(ref.spaceId); }
  }
  const collator = new Intl.Collator(locale, { sensitivity: "base" });
  return [...ordered, ...[...byId.values()].sort((a, b) => collator.compare(a.name, b.name))];
}

/** Whether `spaceId` has a place in the Dock (pinned, in the order or in a folder). */
export function isDockedSpace(dock: DockLayout, spaceId: string): boolean {
  return flattenDock(dock).some((ref) => ref.kind === "space" && ref.spaceId === spaceId);
}

/** Undocked rows are alphabetical: their drop boundary is the end of the Dock, not a false item position. */
export function homeDropTarget(dock: DockLayout, visible: readonly string[], targetId: string, side: "before" | "after") {
  const docked = new Set(flattenDock(dock).flatMap((ref) => ref.kind === "space" ? [ref.spaceId] : []));
  if (docked.has(targetId)) return { targetId, markerId: targetId, side };
  const firstUnlisted = visible.find((id) => !docked.has(id));
  return { targetId: null, markerId: firstUnlisted ?? targetId, side: "before" as const };
}

/** The Dock's keyboard reorder commands are for docked Spaces and stay within pinned boundaries. */
export function homeKeyboardTarget(dock: DockLayout, eligible: readonly string[], sourceId: string, side: "before" | "after") {
  const ids = flattenDock(dock).flatMap((ref) => ref.kind === "space" && eligible.includes(ref.spaceId) ? [ref.spaceId] : []);
  const index = ids.indexOf(sourceId);
  const targetId = index < 0 ? undefined : ids[index + (side === "before" ? -1 : 1)];
  if (targetId === undefined) return null;
  const pinned = (id: string) => dock.pinned.some((ref) => ref.kind === "space" && ref.spaceId === id);
  return pinned(sourceId) !== pinned(targetId) ? null : { targetId, side };
}
