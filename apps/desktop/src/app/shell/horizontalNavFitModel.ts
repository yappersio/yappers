import type { SystemDestination } from "./RegionSlots";

export type NavDestination = SystemDestination | "settings";

/** Most important first; presentation order is independent of overflow priority. */
export const NAV_PRIORITY: readonly NavDestination[] = [
  "home", "messages", "people", "activity", "workspaces", "spaces", "devices", "settings",
];

export interface NavMeasurement {
  id: NavDestination;
  width: number;
}

/** Hidden entries retain their measured widths, so restoring one never needs a trial render. */
export class HorizontalNavFitMemory {
  hidden: NavDestination[] = [];

  measure(items: readonly NavMeasurement[], budget: number, trigger: number, gap: number): NavDestination[] {
    const priority = NAV_PRIORITY.filter(id => items.some(item => item.id === id));
    const width = (ids: readonly NavDestination[], overflow: boolean) =>
      ids.reduce((total, id) => total + items.find(item => item.id === id)!.width, 0) +
      (overflow ? trigger : 0) + Math.max(0, ids.length + Number(overflow) - 1) * gap;
    let keep = priority.length;
    while (keep > 0 && width(priority.slice(0, keep), keep < priority.length) > budget + 0.01) keep--;
    const visible = priority.slice(0, keep);
    // A shorter lower-priority destination may still fit after a longer one overflows.
    // Backfill it rather than leaving usable room beside More.
    for (const id of priority.slice(keep)) {
      const candidate = [...visible, id];
      if (width(candidate, candidate.length < priority.length) <= budget + 0.01) visible.push(id);
    }
    this.hidden = priority.filter(id => !visible.includes(id));
    return this.hidden;
  }
}
