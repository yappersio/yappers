/**
 * The visual line count of a textarea's value at `contentWidth`, for the measured-growth
 * fallback where `field-sizing: content` is missing. It follows the field's wrapping: at spaces
 * where one fits, and inside a word only when the word alone is wider than the field
 * (`overflow-wrap: break-word`). `measure` is the width of a run in the field's own font.
 *
 * The count lets the composer skip a layout read on every keystroke: the field only needs a new
 * height when this number changes.
 */
export function wrappedLineCount(
  text: string,
  measure: (run: string) => number,
  contentWidth: number,
): number {
  if (contentWidth <= 0) return 0;
  const space = measure(" ");
  let lines = 0;
  for (const paragraph of text.replace(/\r\n?/gu, "\n").split("\n")) {
    const words = paragraph.split(/\s+/u).filter((word) => word !== "");
    if (words.length === 0) {
      lines += 1;
      continue;
    }
    let lineWidth = 0;
    for (const word of words) {
      const wordWidth = measure(word);
      if (lineWidth > 0 && lineWidth + space + wordWidth > contentWidth) {
        lines += 1;
        lineWidth = 0;
      }
      if (wordWidth > contentWidth) {
        // A word wider than the field breaks between characters, as `break-word` does.
        if (lineWidth > 0) {
          lines += 1;
          lineWidth = 0;
        }
        for (const character of word) {
          const width = measure(character);
          if (lineWidth > 0 && lineWidth + width > contentWidth) {
            lines += 1;
            lineWidth = 0;
          }
          lineWidth += width;
        }
        continue;
      }
      lineWidth = lineWidth === 0 ? wordWidth : lineWidth + space + wordWidth;
    }
    lines += 1;
  }
  return Math.max(1, lines);
}

/**
 * Whether the canvas estimate is too uncertain to clip. A clipped field shows no scrollbar, so a
 * short estimate would hide the lines below. At the maximum height the estimate can never be
 * trusted (the field is at its cap), and emoji, CJK, Turkish, RTL and long unbroken runs wrap or
 * measure differently from the canvas; those fields scroll instead.
 */
export function estimateMayClip(text: string, height: number, maximum: number): boolean {
  if (height >= maximum) return true;
  if (/[^\t\n\r\x20-\x7E]/u.test(text)) return true;
  if (/\S{24,}/u.test(text)) return true;
  return false;
}

/**
 * The composer's placeholder as it fits one line `width` wide: whole when it fits, else cut at
 * a character boundary and ended with an ellipsis ("Message #welc…"). Chromium draws no
 * ellipsis for a textarea's placeholder and clips it mid-glyph, so the composer hands the
 * field this text. `measure` is the width of a run in the field's own font.
 */
export function fitPlaceholder(text: string, measure: (run: string) => number, width: number): string {
  if (width <= 0 || measure(text) <= width) return text;
  const characters = Array.from(text);
  let low = 0;
  let high = characters.length;
  // The longest prefix whose text plus the ellipsis fits.
  while (low < high) {
    const middle = Math.ceil((low + high) / 2);
    if (measure(`${characters.slice(0, middle).join("").trimEnd()}…`) <= width) low = middle;
    else high = middle - 1;
  }
  return low === 0 ? "…" : `${characters.slice(0, low).join("").trimEnd()}…`;
}
