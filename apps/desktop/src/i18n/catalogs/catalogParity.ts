import { describe, expect, it } from "vitest";

import type { MessageCatalog } from "../types";

type Kind = "string" | "function" | "object" | "other";

function describeKind(value: unknown): Kind {
  if (typeof value === "string") return "string";
  if (typeof value === "function") return "function";
  if (typeof value === "object" && value !== null) return "object";
  return "other";
}

interface StringLeaf {
  path: string;
  en: string;
  translated: string;
}

interface FunctionLeaf {
  path: string;
  en: (...args: unknown[]) => unknown;
  translated: (...args: unknown[]) => unknown;
}

// A small battery of representative arguments applied positionally to every
// catalog function regardless of its real parameter types. Most catalog
// functions are template literals or switches with a default/fallback
// branch, so these probes exercise them meaningfully; functions typed over
// a closed set of literal union values (for example a "left" | "right" |
// "above" | "below" edge, or a backend snapshot object) simply produce no
// result for arguments outside that set -- those attempts are skipped
// rather than treated as failures. Whenever a probe *does* produce a
// string, though, it must be a real, non-empty string in both languages.
const REPRESENTATIVE_ARGS: readonly unknown[] = [0, 1, 5, "test", null];

/**
 * Registers the structural parity checks every non-English catalog owes the
 * English source catalog: identical key sets and value kinds at every level,
 * no blank strings, and no function that returns a blank string for the
 * representative arguments. `translated` additionally checks that a finished
 * translation differs from English in at least 90% of its string leaves; the
 * copied frame catalogs deliberately have no such check until their
 * translation lane replaces every string.
 */
export function describeCatalogParity(
  label: string,
  enCatalog: MessageCatalog,
  catalog: MessageCatalog,
  { translated = false }: { translated?: boolean } = {},
): void {
  const keySetIssues: string[] = [];
  const kindIssues: string[] = [];
  const stringLeaves: StringLeaf[] = [];
  const functionLeaves: FunctionLeaf[] = [];

  function walk(path: string, enNode: unknown, translatedNode: unknown): void {
    const enKind = describeKind(enNode);
    const translatedKind = describeKind(translatedNode);

    if (enKind !== translatedKind) {
      kindIssues.push(
        `${path}: English is "${enKind}" but ${label} is "${translatedKind}"`,
      );
      return;
    }

    switch (enKind) {
      case "string": {
        stringLeaves.push({ path, en: enNode as string, translated: translatedNode as string });
        return;
      }
      case "function": {
        functionLeaves.push({
          path,
          en: enNode as (...args: unknown[]) => unknown,
          translated: translatedNode as (...args: unknown[]) => unknown,
        });
        return;
      }
      case "object": {
        const enRecord = enNode as Record<string, unknown>;
        const translatedRecord = translatedNode as Record<string, unknown>;
        const enKeys = Object.keys(enRecord).sort();
        const translatedKeys = Object.keys(translatedRecord).sort();
        if (enKeys.join("\u0000") !== translatedKeys.join("\u0000")) {
          keySetIssues.push(
            `${path || "(root)"}: key sets differ (English: [${enKeys.join(", ")}], ${label}: [${translatedKeys.join(", ")}])`,
          );
          return;
        }
        for (const key of enKeys) {
          walk(path === "" ? key : `${path}.${key}`, enRecord[key], translatedRecord[key]);
        }
        return;
      }
      default: {
        kindIssues.push(`${path}: unexpected value kind "${enKind}"`);
      }
    }
  }

  walk("", enCatalog, catalog);

  describe(`${label} catalog structural parity with English`, () => {
    it("has identical key sets as the English catalog at every level", () => {
      expect(keySetIssues).toEqual([]);
    });

    it("has the same value kind (string, function, or object) as English at every key", () => {
      expect(kindIssues).toEqual([]);
    });

    it("has no empty or whitespace-only strings", () => {
      expect(stringLeaves.length).toBeGreaterThan(0);
      const blank = stringLeaves.flatMap(({ path, en, translated: value }) => {
        const issues: string[] = [];
        if (en.trim().length === 0) issues.push(`${path} (English)`);
        if (value.trim().length === 0) issues.push(`${path} (${label})`);
        return issues;
      });
      expect(blank).toEqual([]);
    });

    it("every function returns a non-empty string for representative arguments", () => {
      expect(functionLeaves.length).toBeGreaterThan(0);
      const blank: string[] = [];
      for (const { path, en, translated: value } of functionLeaves) {
        const arity = Math.max(en.length, value.length, 1);
        for (const probe of REPRESENTATIVE_ARGS) {
          const args = Array.from({ length: arity }, () => probe);
          for (const [language, fn] of [
            ["English", en],
            [label, value],
          ] as const) {
            let result: unknown;
            try {
              result = fn(...args);
            } catch {
              continue;
            }
            if (typeof result === "string" && result.trim().length === 0) {
              blank.push(`${path} (${language}, args=${JSON.stringify(args)})`);
            }
          }
        }
      }
      expect(blank).toEqual([]);
    });

    if (translated) {
      it("translates at least 90% of string leaves (data such as unit symbols and appMark may match)", () => {
        const total = stringLeaves.length;
        const differing = stringLeaves.filter(({ en, translated: value }) => en !== value).length;
        const ratio = differing / total;
        expect(ratio).toBeGreaterThanOrEqual(0.9);
      });
    }
  });
}
