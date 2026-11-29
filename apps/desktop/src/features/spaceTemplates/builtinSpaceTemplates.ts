// The five starter templates as bundled v1 JSON files. What a template creates (the Space's
// name, its channels) is English whatever the interface language; only the chooser's labels
// (`firstSpace.templates`) follow it. The plan comes from these files, the same reader an
// imported template uses.

import { parseSpaceTemplate } from "./parseSpaceTemplate";
import type { SpaceTemplatePlan } from "./format";

export const BUILTIN_TEMPLATE_IDS = ["gaming", "friends", "study", "community", "creators"] as const;
export type BuiltinTemplateId = (typeof BUILTIN_TEMPLATE_IDS)[number];

const SOURCES = import.meta.glob<unknown>("./builtin/*.json", {
  eager: true,
  import: "default",
});

const cache = new Map<string, SpaceTemplatePlan>();

/** The bundled plan for `id`. */
export function builtinSpaceTemplate(id: BuiltinTemplateId): SpaceTemplatePlan {
  const cached = cache.get(id);
  if (cached !== undefined) return cached;
  const source = SOURCES[`./builtin/${id}.json`];
  if (source === undefined) throw new Error(`built-in template ${id} is missing`);
  const parsed = parseSpaceTemplate(JSON.stringify(source));
  if (!parsed.ok) throw new Error(`built-in template ${id} is invalid: ${parsed.code}`);
  cache.set(id, parsed.plan);
  return parsed.plan;
}

/** Every bundled source, for the validation test. */
export function builtinSpaceTemplateSources(): readonly { path: string; source: unknown }[] {
  return Object.entries(SOURCES).map(([path, source]) => ({ path, source }));
}
