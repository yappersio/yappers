// The colour values of the built-in look files, loaded as text on demand.
// Theme validation composes a file's overrides with the base look, so it needs
// the base's actual values; only the selected look's file is fetched. The
// tokens are parsed with the same reader the contrast tests use.

import { parseLookTokens, type LookTokens } from "./contrastPairs";
import type { LookId } from "./experiences";

const SOURCES = import.meta.glob<string>("../../styles/tokens/looks/*.css", {
  query: "?raw",
  import: "default",
});

export async function loadLookTokens(look: LookId): Promise<LookTokens> {
  const key = `../../styles/tokens/looks/${look}.css`;
  const load = SOURCES[key];
  if (load === undefined) throw new Error(`no colour file for ${look}`);
  return parseLookTokens(await load());
}
