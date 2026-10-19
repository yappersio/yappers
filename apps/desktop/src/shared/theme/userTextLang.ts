// User-written text (person, Space, channel, category and role names) is drawn
// exactly as typed in every look: elements that show it carry `data-user-text`,
// which turns off the look's casing (styles/base/user-text.css). Only derived
// art built outside the DOM -- initials and Space codes -- still case-maps a
// name, and does it in the name's own language, never the UI's, so a cached
// picture never changes when the UI language does.

/** Dotless i, dotted capital I, s-cedilla and g-breve, both cases. */
const TURKISH_LETTERS = /[ıİşŞğĞ]/;

/** The locale to case-map a name with outside the DOM: Turkish when it has Turkish-only letters, else English. */
export function userTextLocale(text: string): "tr" | "en" {
  return TURKISH_LETTERS.test(text) ? "tr" : "en";
}
