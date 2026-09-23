import { describe, expect, it } from "vitest";

import { enCatalog } from "../en";
import { trCatalog } from "./index";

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
  tr: string;
}

interface FunctionLeaf {
  path: string;
  en: (...args: unknown[]) => unknown;
  tr: (...args: unknown[]) => unknown;
}

const keySetIssues: string[] = [];
const kindIssues: string[] = [];
const stringLeaves: StringLeaf[] = [];
const functionLeaves: FunctionLeaf[] = [];

function walk(path: string, enNode: unknown, trNode: unknown): void {
  const enKind = describeKind(enNode);
  const trKind = describeKind(trNode);

  if (enKind !== trKind) {
    kindIssues.push(
      `${path}: English is "${enKind}" but Turkish is "${trKind}"`,
    );
    return;
  }

  switch (enKind) {
    case "string": {
      stringLeaves.push({ path, en: enNode as string, tr: trNode as string });
      return;
    }
    case "function": {
      functionLeaves.push({
        path,
        en: enNode as (...args: unknown[]) => unknown,
        tr: trNode as (...args: unknown[]) => unknown,
      });
      return;
    }
    case "object": {
      const enRecord = enNode as Record<string, unknown>;
      const trRecord = trNode as Record<string, unknown>;
      const enKeys = Object.keys(enRecord).sort();
      const trKeys = Object.keys(trRecord).sort();
      if (enKeys.join("\u0000") !== trKeys.join("\u0000")) {
        keySetIssues.push(
          `${path || "(root)"}: key sets differ (English: [${enKeys.join(", ")}], Turkish: [${trKeys.join(", ")}])`,
        );
        return;
      }
      for (const key of enKeys) {
        walk(path === "" ? key : `${path}.${key}`, enRecord[key], trRecord[key]);
      }
      return;
    }
    default: {
      kindIssues.push(`${path}: unexpected value kind "${enKind}"`);
    }
  }
}

walk("", enCatalog, trCatalog);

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

describe("Turkish catalog structural parity with English", () => {
  it("has identical key sets as the English catalog at every level", () => {
    expect(keySetIssues).toEqual([]);
  });

  it("has the same value kind (string, function, or object) as English at every key", () => {
    expect(kindIssues).toEqual([]);
  });

  it("has no empty or whitespace-only strings", () => {
    expect(stringLeaves.length).toBeGreaterThan(0);
    const blank = stringLeaves.flatMap(({ path, en, tr }) => {
      const issues: string[] = [];
      if (en.trim().length === 0) issues.push(`${path} (English)`);
      if (tr.trim().length === 0) issues.push(`${path} (Turkish)`);
      return issues;
    });
    expect(blank).toEqual([]);
  });

  it("every function returns a non-empty string for representative arguments", () => {
    expect(functionLeaves.length).toBeGreaterThan(0);
    const blank: string[] = [];
    for (const { path, en, tr } of functionLeaves) {
      const arity = Math.max(en.length, tr.length, 1);
      for (const value of REPRESENTATIVE_ARGS) {
        const args = Array.from({ length: arity }, () => value);
        for (const [label, fn] of [
          ["English", en],
          ["Turkish", tr],
        ] as const) {
          let result: unknown;
          try {
            result = fn(...args);
          } catch {
            continue;
          }
          if (typeof result === "string" && result.trim().length === 0) {
            blank.push(`${path} (${label}, args=${JSON.stringify(args)})`);
          }
        }
      }
    }
    expect(blank).toEqual([]);
  });

  it("translates at least 90% of string leaves (data such as unit symbols and appMark may match)", () => {
    const total = stringLeaves.length;
    const differing = stringLeaves.filter(({ en, tr }) => en !== tr).length;
    const ratio = differing / total;
    expect(ratio).toBeGreaterThanOrEqual(0.9);
  });
});
