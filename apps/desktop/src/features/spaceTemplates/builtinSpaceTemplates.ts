// The eight starter templates as bundled v1 JSON files, one per language.
// The chooser's labels stay in `firstSpace.templates`; the plan (names,
// channels, ordering) comes from these files, the same reader an imported
// template uses.

import { parseSpaceTemplate } from "./parseSpaceTemplate";
import type { SpaceTemplatePlan } from "./format";

export const BUILTIN_TEMPLATE_IDS = [
  "gaming",
  "friends",
  "study",
  "community",
  "creators",
  "school",
  "local",
  "fantasy-rpg",
] as const;
export type BuiltinTemplateId = (typeof BUILTIN_TEMPLATE_IDS)[number];

const SOURCES = import.meta.glob<unknown>("./builtin/*/*.json", {
  eager: true,
  import: "default",
});

const cache = new Map<string, SpaceTemplatePlan>();

/** The bundled plan for `locale` and `id`, falling back to English. */
export function builtinSpaceTemplate(locale: string, id: BuiltinTemplateId): SpaceTemplatePlan {
  const key = `${locale}:${id}`;
  const cached = cache.get(key);
  if (cached !== undefined) return cached;
  const source = SOURCES[`./builtin/${locale}/${id}.json`]
    ?? SOURCES[`./builtin/en/${id}.json`];
  if (source === undefined) throw new Error(`built-in template ${locale}/${id} is missing`);
  const parsed = parseSpaceTemplate(JSON.stringify(source));
  if (!parsed.ok) throw new Error(`built-in template ${locale}/${id} is invalid: ${parsed.code}`);
  cache.set(key, parsed.plan);
  return parsed.plan;
}

/** Every bundled source, for the validation test. */
export function builtinSpaceTemplateSources(): readonly { path: string; source: unknown }[] {
  return Object.entries(SOURCES).map(([path, source]) => ({ path, source }));
}
