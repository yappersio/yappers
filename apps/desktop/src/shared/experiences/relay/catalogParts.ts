// Splitting the Relay catalog's templates around the parts the markup sets
// apart: a user-typed name (in its own language, 3.6) or the lime word.

/** "Resolving {name}" split around its one `{name}`: the text before and after it. */
export function aroundName(template: string): [before: string, after: string] {
  const at = template.indexOf("{name}");
  return at < 0 ? [template, ""] : [template.slice(0, at), template.slice(at + "{name}".length)];
}

/** "People connect [directly]" split into the text before, inside and after its brackets. */
export function markedWord(template: string): [before: string, word: string, after: string] {
  const open = template.indexOf("[");
  const close = template.indexOf("]", open + 1);
  if (open < 0 || close < 0) return [template, "", ""];
  return [template.slice(0, open), template.slice(open + 1, close), template.slice(close + 1)];
}
