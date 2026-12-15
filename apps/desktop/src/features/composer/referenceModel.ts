// #220: the references the composer records when the "#" or "@" picker writes a
// name. A span is UTF-16 code units of the draft. An edit inside a span drops
// the reference; an edit before it shifts it; an edit after it leaves it. Pure.

import type { SpaceReference } from "../../state/sendIntents";

/** The span a pick wrote: the marker and the name, not the space after it. */
export function pickedReference(
  tokenStart: number,
  marker: "#" | "@",
  name: string,
  kind: SpaceReference["kind"],
  id: string,
): SpaceReference {
  return { start: tokenStart, end: tokenStart + marker.length + name.length, kind, id };
}

/**
 * `references` after `previous` became `next`: one whose span an edit overlaps is dropped; one
 * after the edit shifts by the length change; one before it stays.
 *
 * Two texts often allow more than one single edit between them: deleting "#news \n" from
 * "#news \n#staff " reads equally as deleting "news \n#" after the shared leading "#". Of the
 * edits the texts allow, the one that keeps the most references is taken (G0 finding 2: the greedy
 * reading dropped the surviving private channel's span, and its name went out in clear text).
 */
export function adjustReferences(
  previous: string,
  next: string,
  references: readonly SpaceReference[],
): SpaceReference[] {
  if (previous === next) return [...references];
  const shortest = Math.min(previous.length, next.length);
  let prefix = 0;
  while (prefix < shortest && previous[prefix] === next[prefix]) prefix += 1;
  let suffix = 0;
  while (suffix < shortest && previous[previous.length - 1 - suffix] === next[next.length - 1 - suffix]) suffix += 1;
  const delta = next.length - previous.length;
  // The edit starts at `editStart` in both texts and keeps `previous`'s last `tail` units: any start
  // in [lowest, prefix] fits both the shared prefix and the shared suffix.
  const lowest = Math.max(0, shortest - suffix);
  const tailOf = (editStart: number) => Math.min(suffix, shortest - editStart);
  // In that range the edit keeps one width, and the spans it overlaps at a start `a` are those
  // starting before `a + width` less those ending by `a` -- two binary searches over the spans'
  // sorted bounds. The count only changes where an edit boundary meets a span's, so only those
  // starts are tried: O(n log n) in the references, never a pass over them per candidate (G0 6).
  const width = previous.length - shortest;
  let editStart = prefix;
  if (lowest < prefix && references.length > 0) {
    const starts: number[] = [];
    const ends: number[] = [];
    for (const reference of references) {
      starts.push(reference.start);
      ends.push(reference.end);
    }
    starts.sort((left, right) => left - right);
    ends.sort((left, right) => left - right);
    const below = (sorted: number[], bound: number) => {
      let low = 0;
      let high = sorted.length;
      while (low < high) {
        const middle = (low + high) >> 1;
        if (sorted[middle]! < bound) low = middle + 1;
        else high = middle;
      }
      return low;
    };
    const dropped = (start: number) => below(starts, start + width) - below(ends, start + 1);
    let fewest = dropped(prefix);
    const consider = (candidate: number) => {
      if (candidate < lowest || candidate > prefix || fewest === 0) return;
      const count = dropped(candidate);
      if (count < fewest) {
        fewest = count;
        editStart = candidate;
      }
    };
    consider(lowest);
    for (let index = 0; index < starts.length && fewest > 0; index += 1) {
      consider(ends[index]!);
      consider(starts[index]! - width);
      consider(starts[index]! - width + 1);
    }
  }
  const editEnd = previous.length - tailOf(editStart);
  const kept: SpaceReference[] = [];
  for (const reference of references) {
    if (editStart < reference.end && editEnd > reference.start) continue;
    if (editEnd <= reference.start) {
      kept.push({ ...reference, start: reference.start + delta, end: reference.end + delta });
    } else {
      kept.push(reference);
    }
  }
  return kept;
}

/**
 * `references` for the trimmed text a send carries: leading and trailing
 * whitespace the composer strips shift and clip them.
 */
export function referencesForSend(
  raw: string,
  trimmed: string,
  references: readonly SpaceReference[],
): SpaceReference[] {
  const leading = raw.length - raw.trimStart().length;
  return references
    .map((reference) => ({
      ...reference,
      start: reference.start - leading,
      end: reference.end - leading,
    }))
    .filter((reference) => reference.start >= 0 && reference.end <= trimmed.length)
    .sort((left, right) => left.start - right.start);
}
