// The language of a user-written string inside an uppercase role
// (design-system 3.6): Space, channel and category names on signs, doors and
// portal cards are wrapped in `<span lang>` with their own language, never
// the UI's, so "Night Owls" stays "NIGHT OWLS" in a Turkish UI and "Sisli"
// with its Turkish letters uppercases with a dotted capital I in an English
// one. Only the letters that exist in Turkish and not in English decide.

/** Dotless i, dotted capital I, s-cedilla and g-breve, both cases. */
const TURKISH_LETTERS = /[\u0131\u0130\u015f\u015e\u011f\u011e]/;

export function userTextLang(text: string): "tr" | "en" {
  return TURKISH_LETTERS.test(text) ? "tr" : "en";
}
