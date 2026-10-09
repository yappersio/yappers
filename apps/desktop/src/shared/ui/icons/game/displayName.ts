import type { GameIconDef } from "./types";

export type IconDisplayNames = Readonly<Record<string, string>>;

/** Local UI names never rewrite a vendor definition or an unknown/custom identifier. */
export function iconDisplayName(
  id: string,
  definition: Pick<GameIconDef, "name"> | null | undefined,
  names: IconDisplayNames,
): string {
  return names[id] ?? definition?.name ?? id;
}
