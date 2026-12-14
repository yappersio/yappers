// Splitting the Relay catalog's templates around the parts the markup sets
// apart: a user-typed name (in its own language, 3.6) or the lime word.

/** "Resolving {name}" split around its one `{name}`: the text before and after it. */
export function aroundName(template: string): [before: string, after: string] {
  const at = template.indexOf("{name}");
  return at < 0 ? [template, ""] : [template.slice(0, at), template.slice(at + "{name}".length)];
}
