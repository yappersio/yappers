// What fits in Relay's door column (design-system 4.6 "Door column"): a
// pure model of its rows, so the overflow decision depends only on the
// room, never on which items are hidden at the moment (hiding an item never
// changes what the next measurement sees, so it cannot flip-flop).
//
// Rows, top to bottom: each Space door is a row of its own (a hidden door
// stays in the flow as a zero-height line break, so the runs around it never
// merge); people, devices and groups between doors form runs of small
// squares, `perRow` to a row; then the two pinned buttons (create and join);
// then the squares after the last door with "More". Overflow follows the
// switcher contract: a whole prefix in item order plus the current Space,
// the rest into "More", whose square is reserved once anything overflows.

export type DoorColumnEntry = "door" | "square";

export interface DoorColumnMetrics {
  door: number;
  square: number;
  /** The create and join buttons, with the gap between them. */
  actions: number;
  /** The gap above every row. */
  gap: number;
  perRow: number;
}

/**
 * The skin's measures (shell-relay.css): 80 x 124 doors, 24 px squares three to a row, and the create
 * and join buttons, two 80 x 30 boxes 6 px apart.
 */
export const DOOR_COLUMN: DoorColumnMetrics = { door: 124, square: 24, actions: 66, gap: 8, perRow: 3 };

/** The index of the last door, or -1: the squares after it ride under the buttons. */
export function lastDoor(entries: readonly DoorColumnEntry[]): number {
  return entries.lastIndexOf("door");
}

/** The height of the rows the `shown` entries take, with the buttons and, when asked, the "More" square. */
export function columnHeight(
  entries: readonly DoorColumnEntry[],
  shown: (index: number) => boolean,
  actions: boolean,
  more: boolean,
  metrics: DoorColumnMetrics = DOOR_COLUMN,
): number {
  const rows = (squares: number) => Math.ceil(squares / metrics.perRow) * (metrics.square + metrics.gap);
  const split = lastDoor(entries);
  let total = 0;
  let run = 0;
  for (let index = 0; index <= split; index += 1) {
    if (entries[index] === "door") {
      total += rows(run);
      run = 0;
      if (shown(index)) total += metrics.door + metrics.gap;
    } else if (shown(index)) {
      run += 1;
    }
  }
  total += rows(run);
  if (actions) total += metrics.actions + metrics.gap;
  let trailing = more ? 1 : 0;
  for (let index = split + 1; index < entries.length; index += 1) if (shown(index)) trailing += 1;
  return total + rows(trailing);
}

/**
 * The entries to hide (indices into `entries`) in `available` px: none when
 * everything fits; else the longest prefix that fits with the current door
 * (`current`, -1 for none) and the "More" square, the rest hidden.
 */
export function doorColumnOverflow(
  entries: readonly DoorColumnEntry[],
  current: number,
  available: number,
  actions: boolean,
  metrics: DoorColumnMetrics = DOOR_COLUMN,
): number[] {
  if (columnHeight(entries, () => true, actions, false, metrics) <= available) return [];
  const shown = new Set<number>(current >= 0 ? [current] : []);
  let full = false;
  entries.forEach((_, index) => {
    if (full || index === current) return;
    shown.add(index);
    if (columnHeight(entries, (other) => shown.has(other), actions, true, metrics) > available) {
      shown.delete(index);
      full = true;
    }
  });
  return entries.map((_, index) => index).filter((index) => !shown.has(index));
}
