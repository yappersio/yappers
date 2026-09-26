// Relay's avatars (design-system 4.6, 11.7; the mockup's `identicon`): a
// square identicon derived from the account id -- a 3 x 5 pattern mirrored
// into a 7 x 7 grid with a one-cell margin, in the person's colour on its
// tile. The person's colour is `people[fnv1a32(accountId) % n]`, the same
// rule every experience uses for author names (11.3). Initials are not drawn:
// the identicon is the person's mark, and the avatar's accessible name
// carries the name.

import { fnv1a32, subRandom } from "../../../ui/art/seed";
import type { LookId } from "../../../theme/experiences";
import { RELAY_DARK_PALETTE } from "../palettes";

/** The probability of a lit cell (the mockup's 0.52). */
const CELL_ON = 0.52;
/** Fewer lit cells than this get a centre bar, so no identicon is nearly empty. */
const MIN_CELLS = 5;

/** The lit cells of `seed`'s identicon in the 7 x 7 grid, as `[x, y]`. */
export function identiconCells(seed: string): Array<[number, number]> {
  const random = subRandom(seed, "relay:identicon");
  const cells: Array<[number, number]> = [];
  let lit = 0;
  for (let y = 0; y < 5; y += 1) {
    for (let x = 0; x < 3; x += 1) {
      if (random() < CELL_ON) {
        lit += 1;
        cells.push([x + 1, y + 1]);
        if (x < 2) cells.push([5 - x, y + 1]);
      }
    }
  }
  if (lit < MIN_CELLS) cells.push([3, 2], [3, 3], [3, 4]);
  return cells;
}

export function renderAvatar(seed: string, _initials: string, _look: LookId, px: number): string {
  const people = RELAY_DARK_PALETTE.people;
  const person = people[fnv1a32(seed) % people.length];
  const cells = identiconCells(seed)
    .map(([x, y]) => `M${x} ${y}h1v1h-1Z`)
    .join("");
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}" viewBox="0 0 7 7" shape-rendering="crispEdges"><rect width="7" height="7" fill="${person.a}"/><path d="${cells}" fill="${person.ink}"/></svg>`;
}
