import { describe, expect, it } from "vitest";

import { DOOR_COLUMN, columnHeight, doorColumnOverflow, type DoorColumnEntry } from "./doorLayout";

/** A, P1, B, P2, C, P3, D: people docked between the Space doors (the reviewer's case). */
const DOCKED: DoorColumnEntry[] = ["door", "square", "door", "square", "door", "square", "door"];

function shownHeight(entries: readonly DoorColumnEntry[], hidden: readonly number[]): number {
  const set = new Set(hidden);
  return columnHeight(entries, (index) => !set.has(index), true, hidden.length > 0);
}

describe("Relay door column overflow", () => {
  it("reserves the measured full-size ghost cells before deciding whether footer decoration fits", () => {
    const entries: DoorColumnEntry[] = ["door", "door", "door", "door"];
    expect(doorColumnOverflow(entries, 0, 660, true)).toEqual([]);
    const metrics = { ...DOOR_COLUMN, actions: 2 * DOOR_COLUMN.door + 6 };
    expect(doorColumnOverflow(entries, 0, 660, true, metrics).length).toBeGreaterThan(0);
  });
  it("settles people docked between doors at 576 px, and the result fits", () => {
    const hidden = doorColumnOverflow(DOCKED, 0, 576, true);
    expect(hidden.length).toBeGreaterThan(0);
    expect(shownHeight(DOCKED, hidden)).toBeLessThanOrEqual(576);
    // The decision reads only the room: asking again with the same room gives the same answer.
    for (let round = 0; round < 5; round += 1) expect(doorColumnOverflow(DOCKED, 0, 576, true)).toEqual(hidden);
  });

  it("never hides more when the room grows (no oscillation across sizes)", () => {
    let previous = Infinity;
    for (let available = 300; available <= 900; available += 1) {
      const hidden = doorColumnOverflow(DOCKED, 2, available, true);
      expect(hidden.length).toBeLessThanOrEqual(previous);
      expect(hidden).not.toContain(2);
      expect(shownHeight(DOCKED, hidden)).toBeLessThanOrEqual(available);
      previous = hidden.length;
    }
  });

  it("hides a whole suffix in item order and keeps the current door", () => {
    const entries: DoorColumnEntry[] = ["door", "door", "door", "door", "door", "door"];
    const hidden = doorColumnOverflow(entries, 5, 3 * (DOOR_COLUMN.door + DOOR_COLUMN.gap) + 120, true);
    expect(hidden).toEqual([2, 3, 4]);
  });

  it("hides nothing when everything fits, without reserving More", () => {
    const entries: DoorColumnEntry[] = ["door", "door", "square", "square", "square"];
    const exact = columnHeight(entries, () => true, true, false);
    expect(doorColumnOverflow(entries, 0, exact, true)).toEqual([]);
    expect(doorColumnOverflow(entries, 0, exact - 1, true).length).toBeGreaterThan(0);
  });

  it("lets the squares after the last door overflow into More", () => {
    const entries: DoorColumnEntry[] = ["door", "door", ...Array.from({ length: 30 }, (): DoorColumnEntry => "square")];
    const available = 2 * (DOOR_COLUMN.door + DOOR_COLUMN.gap) + DOOR_COLUMN.actions + DOOR_COLUMN.gap + 3 * (DOOR_COLUMN.square + DOOR_COLUMN.gap);
    const hidden = doorColumnOverflow(entries, 0, available, true);
    expect(hidden).not.toContain(0);
    expect(hidden).not.toContain(1);
    // Three rows of three hold eight squares and "More".
    expect(entries.length - 2 - hidden.length).toBe(8);
    expect(shownHeight(entries, hidden)).toBeLessThanOrEqual(available);
  });
});
