/**
 * HUNT-pairing-1/2: the reverse-pairing word picker, by position. The host shuffles the four
 * words with three decoys and keeps the right set to itself; the picker only counts taps, so
 * nothing on this side can tell a right set from a wrong one. A repeated word is two positions.
 */

/** The four positions a person may pick. */
export const PICK_COUNT = 4;

/** Toggles `index`: a picked position is released; a fifth pick is ignored. */
export function togglePick(selected: readonly number[], index: number): number[] {
  if (selected.includes(index)) return selected.filter((item) => item !== index);
  return selected.length < PICK_COUNT ? [...selected, index] : [...selected];
}

/** "They match" turns on once any four positions are picked, right or wrong. */
export function pickReady(selected: readonly number[]): boolean {
  return selected.length === PICK_COUNT;
}

/** The words at the picked positions, for the host to compare. */
export function pickedWords(candidates: readonly string[], selected: readonly number[]): string[] {
  return selected.map((index) => candidates[index]).filter((word): word is string => word !== undefined);
}
