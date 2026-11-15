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
 */
export function adjustReferences(
  previous: string,
  next: string,
  references: readonly SpaceReference[],
): SpaceReference[] {
  if (previous === next) return [...references];
  let prefix = 0;
  const shortest = Math.min(previous.length, next.length);
  while (prefix < shortest && previous[prefix] === next[prefix]) prefix += 1;
  let suffix = 0;
  while (
    suffix < shortest - prefix &&
    previous[previous.length - 1 - suffix] === next[next.length - 1 - suffix]
  ) {
    suffix += 1;
  }
  const editStart = prefix;
  const editEnd = previous.length - suffix;
  const delta = next.length - previous.length;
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
