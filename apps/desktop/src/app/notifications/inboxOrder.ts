/** Preserve held rows on source resolution; fresh news enters at the top of its date group. */
export function nextInboxOrder(previous: readonly string[], sorted: readonly string[]): string[] {
  const held = new Set(previous),
    visible = new Set(sorted);
  return [...sorted.filter((id) => !held.has(id)), ...previous.filter((id) => visible.has(id))];
}

/** The newest `size` rows and whether older rows remain (m42's on-demand window). */
export function inboxPageWindow<T>(
  rows: readonly T[],
  size: number,
): { rows: readonly T[]; more: boolean } {
  const count = Math.max(0, Math.min(size, rows.length));
  return { rows: rows.slice(0, count), more: count < rows.length };
}

/** The next window after one page, never past the total. */
export function nextInboxPage(size: number, total: number, pageSize: number): number {
  return Math.min(total, Math.max(0, size) + Math.max(1, pageSize));
}
