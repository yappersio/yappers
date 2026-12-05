// A docked sheet's chosen width, shared without coupling art to the sheet component: the context
// column's resizer writes it, and a night place keys its box cache by it. It is remembered on this
// device (never part of the layout document), so a column keeps its width across restarts.

const KEY_PREFIX = "hub.sheet-width.";
const widths = new Map<string, number>();

function storage(): Storage | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

/** The width the user last chose for `id`'s docked sheet, or null when it still follows the layout. */
export function sessionSheetWidth(id: string | undefined): number | null {
  if (id === undefined) return null;
  const held = widths.get(id);
  if (held !== undefined) return held;
  const raw = storage()?.getItem(KEY_PREFIX + id);
  const value = raw === null || raw === undefined ? NaN : Number(raw);
  if (!Number.isFinite(value) || value <= 0) return null;
  widths.set(id, value);
  return value;
}

/** Remembers `width` for `id` on this device. */
export function rememberSheetWidth(id: string | undefined, width: number): void {
  if (id === undefined) return;
  widths.set(id, width);
  try {
    storage()?.setItem(KEY_PREFIX + id, String(width));
  } catch {
    // A full or blocked store keeps the session's width only.
  }
}
