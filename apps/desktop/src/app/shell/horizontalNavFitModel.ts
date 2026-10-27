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
    while (keep > 0 && width(priority.slice(0, keep), keep < priority.length) > budget + 0.5) keep--;
    // A returning item clears four CSS pixels; shrinking is immediate.
    while (keep > 0 && priority.length - keep < this.hidden.length &&
           width(priority.slice(0, keep), keep < priority.length) + 4 > budget) keep--;
    this.hidden = priority.slice(keep);
    return this.hidden;
  }
}
