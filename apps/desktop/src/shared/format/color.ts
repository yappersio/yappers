/** Opaque house-picker input, normalized to #rrggbb. */
export function normalizeHex(text: string): string | null {
  const match = /^#?([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(text.trim());
  if (!match) return null;
  const digits = match[1].length === 3 ? [...match[1]].map(c => c + c).join("") : match[1];
  return "#" + digits.toLowerCase();
}
