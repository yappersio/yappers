/** Preserve held rows on source resolution; fresh news enters at the top of its date group. */
export function nextInboxOrder(previous: readonly string[], sorted: readonly string[]): string[] {
  const held = new Set(previous),
    visible = new Set(sorted);
  return [...sorted.filter((id) => !held.has(id)), ...previous.filter((id) => visible.has(id))];
}
