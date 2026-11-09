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


/** Undocked rows are alphabetical: their drop boundary is the end of the Dock, not a false item position. */
export function homeDropTarget(dock: DockLayout, visible: readonly string[], targetId: string, side: "before" | "after") {
  const docked = new Set(flattenDock(dock).flatMap((ref) => ref.kind === "space" ? [ref.spaceId] : []));
  if (docked.has(targetId)) return { targetId, markerId: targetId, side };
  const firstUnlisted = visible.find((id) => !docked.has(id));
  return { targetId: null, markerId: firstUnlisted ?? targetId, side: "before" as const };
}

