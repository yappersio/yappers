import type { SystemDestination } from "./RegionSlots";

export type NavDestination = SystemDestination | "settings";

/** Most important first; presentation order is independent of overflow priority. */
export const NAV_PRIORITY: readonly NavDestination[] = [
  "home", "messages", "people", "activity", "workspaces", "spaces", "devices", "settings",
];

/** Sub-pixel noise from summing fractional widths; never a buffer. */
export const FIT_TOLERANCE = 0.01;

export interface NavMeasurement {
  id: NavDestination;
  width: number;
}

/** Cached skin widths restore destinations without trial renders. */
export function fitNav(
  items: readonly NavMeasurement[], budget: number, trigger: number, gap: number,
): NavDestination[] {
  const priority = NAV_PRIORITY.filter(id => items.some(item => item.id === id));
  const widths = new Map(items.map(item => [item.id, item.width]));
  const fits = (ids: readonly NavDestination[]) => {
    const more = ids.length < priority.length ? trigger + gap : 0;
    return ids.reduce((sum, id) => sum + widths.get(id)! + gap, more - gap) <=
      budget + FIT_TOLERANCE;
  };
  let keep = priority.length;
  while (keep > 0 && !fits(priority.slice(0, keep))) keep--;
  const visible = priority.slice(0, keep);
  // A shorter lower-priority destination may still fit beside More after a longer one left.
  for (const id of priority.slice(keep)) if (fits([...visible, id])) visible.push(id);
  return priority.filter(id => !visible.includes(id));
}
