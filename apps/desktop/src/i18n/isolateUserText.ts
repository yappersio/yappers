// A name the catalogs put into a sentence ("Block {name}?") is user-written, and may carry
// direction marks it never closes: a right-to-left override at its end would draw the app's own
// words after it backwards. Every string a catalog function is given passes through
// `isolateUserText`: text with a direction mark becomes a first-strong isolate (FSI ... PDI), with
// what it left open closed inside it and any stray closing mark that would end the isolate early
// dropped. Text without a direction mark (nearly every name, every code, link and number) is
// returned exactly as it was, so copies, comparisons and tests see the same text.
//
// The catalogs apply it once, at their export (`isolateCatalog`). Modules that import a catalog
// file directly instead of `enCatalog`/`trCatalog` bypass it.

const FSI = "⁨";
const PDI = "⁩";
const PDF = "‬";
/** Embeddings and overrides (closed by PDF), isolates (closed by PDI), PDF, PDI and the marks. */
const DIRECTION = /[؜‎‏‪-‮⁦-⁩]/u;
const OPEN_EMBEDDING = new Set(["‪", "‫", "‭", "‮"]);
const OPEN_ISOLATE = new Set(["⁦", "⁧", "⁨"]);

/** `text` isolated when it carries a direction mark; otherwise `text` itself. */
export function isolateUserText(text: string): string {
  if (!DIRECTION.test(text)) return text;
  const open: ("embedding" | "isolate")[] = [];
  let body = "";
  for (const character of text) {
    if (OPEN_EMBEDDING.has(character)) {
      open.push("embedding");
    } else if (OPEN_ISOLATE.has(character)) {
      open.push("isolate");
    } else if (character === PDF) {
      // A PDF closes the last embedding, never past an isolate.
      if (open.at(-1) !== "embedding") continue;
      open.pop();
    } else if (character === PDI) {
      // A PDI closes the last isolate and the embeddings inside it.
      const at = open.lastIndexOf("isolate");
      if (at < 0) continue;
      open.length = at;
    }
    body += character;
  }
  const closers = open.reverse().map((kind) => (kind === "embedding" ? PDF : PDI)).join("");
  return `${FSI}${body}${closers}${PDI}`;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

function isolateArguments<F extends (...args: never[]) => unknown>(message: F): F {
  return ((...args: unknown[]) =>
    message(
      ...(args.map((argument) =>
        typeof argument === "string" ? isolateUserText(argument) : argument,
      ) as never[]),
    )) as unknown as F;
}

/** `catalog` with every message function isolating the strings it is given (see above). */
export function isolateCatalog<T>(catalog: T): T {
  if (typeof catalog === "function") {
    return isolateArguments(catalog as (...args: never[]) => unknown) as T;
  }
  if (!isPlainObject(catalog)) return catalog;
  const result: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(catalog)) result[key] = isolateCatalog(value);
  return result as T;
}
