// Turkish vowel harmony for the words a catalog puts after a user-typed name.

const BACK = "aıou";
const FRONT = "eiöü";

/**
 * The conjunction "da" or "de" after `word` ("Aiko Tanaka da", "Deniz de"): the word's last vowel
 * decides; a word without a Turkish vowel ("XYZ") takes "de", as it is read letter by letter.
 */
export function daDe(word: string): "da" | "de" {
  const lower = word.toLocaleLowerCase("tr");
  for (let index = lower.length - 1; index >= 0; index -= 1) {
    const letter = lower[index];
    if (BACK.includes(letter)) return "da";
    if (FRONT.includes(letter)) return "de";
  }
  return "de";
}
