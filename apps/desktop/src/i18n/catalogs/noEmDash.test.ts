import { describe, expect, it } from "vitest";

import { deCatalog } from "./de";
import { enCatalog } from "./en";
import { esCatalog } from "./es";
import { frCatalog } from "./fr";
import { ptBrCatalog } from "./pt-BR";
import { trCatalog } from "./tr";

// The owner's copy rule (2026-11-29): no em dash in user-visible copy. This guard walks every
// catalog string and every function's output, so an em dash cannot come back through a later edit.
const CATALOGS = {
  English: enCatalog,
  German: deCatalog,
  Spanish: esCatalog,
  French: frCatalog,
  "Portuguese (Brazil)": ptBrCatalog,
  Turkish: trCatalog,
} as const;

const PROBES: readonly unknown[] = [0, 1, 2, 5, "test", "other", null];

function emDashes(value: unknown, path: string, found: string[]): void {
  if (typeof value === "string") {
    if (value.includes("\u2014")) found.push(path);
    return;
  }
  if (typeof value === "function") {
    for (const probe of PROBES) {
      for (const arity of [1, 2, 3]) {
        try {
          const result = (value as (...args: unknown[]) => unknown)(...Array.from({ length: arity }, () => probe));
          if (typeof result === "string" && result.includes("\u2014")) {
            found.push(`${path}(${JSON.stringify(probe)} x${arity})`);
          }
        } catch {
          // A closed union or an object parameter rejects the probe: another probe may fit.
        }
      }
    }
    return;
  }
  if (value !== null && typeof value === "object") {
    for (const [key, child] of Object.entries(value)) {
      emDashes(child, path === "" ? key : `${path}.${key}`, found);
    }
  }
}

describe("catalog copy has no em dash", () => {
  it.each(Object.entries(CATALOGS))("%s", (_label, catalog) => {
    const found: string[] = [];
    emDashes(catalog, "", found);
    expect(found).toEqual([]);
  });
});
