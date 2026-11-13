// A docked sheet's session width, shared without coupling art to the sheet component:
// the context column's resizer writes it, and a night place keys its box cache by it.

const sessionWidths = new Map<string, number>();

/** The width the user last chose for `id`'s docked sheet, or null when it still follows the layout. */
export function sessionSheetWidth(id: string | undefined): number | null {
  return id === undefined ? null : sessionWidths.get(id) ?? null;
}

/** Remembers `width` for `id` for this session (never part of the layout document). */
export function rememberSheetWidth(id: string | undefined, width: number): void {
  if (id !== undefined) sessionWidths.set(id, width);
}
