import { describe, expect, it } from "vitest";

import { enCatalog } from "./catalogs/en";
import { loadCatalog } from "./catalogs/loadCatalog";
import { isolateCatalog, isolateUserText } from "./isolateUserText";

const FSI = "⁨";
const PDI = "⁩";
const RLO = "‮";
const PDF = "‬";

describe("isolateUserText", () => {
  it("leaves text without direction marks exactly as it is", () => {
    for (const text of ["Ada", "", "محمد", "Şahin 🎲", "hubfriend1:ABC_-x", "https://a.b/c"]) {
      expect(isolateUserText(text)).toBe(text);
    }
  });

  it("isolates text with a direction mark and closes what it left open", () => {
    expect(isolateUserText(`Ada${RLO}`)).toBe(`${FSI}Ada${RLO}${PDF}${PDI}`);
    expect(isolateUserText(`a⁧b`)).toBe(`${FSI}a⁧b${PDI}${PDI}`);
    expect(isolateUserText(`a‏b`)).toBe(`${FSI}a‏b${PDI}`);
  });

  it("drops a closing mark that would close the isolate around it", () => {
    expect(isolateUserText(`${PDI}${RLO}x`)).toBe(`${FSI}${RLO}x${PDF}${PDI}`);
    expect(isolateUserText(`${PDF}x`)).toBe(`${FSI}x${PDI}`);
    // A balanced pair stays.
    expect(isolateUserText(`${RLO}x${PDF}`)).toBe(`${FSI}${RLO}x${PDF}${PDI}`);
  });
});

describe("the catalogs", () => {
  it("isolate a name with a direction mark where they put it into a sentence", async () => {
    const tr = await loadCatalog("tr");
    for (const catalog of [enCatalog, tr]) {
      const title = catalog.people.blockMemberTitle(`Mallory${RLO}`);
      expect(title).toContain(`${FSI}Mallory${RLO}${PDF}${PDI}`);
      expect(catalog.people.blockMemberTitle("Ada")).not.toContain(FSI);
    }
    expect(enCatalog.people.blockMemberTitle("Ada")).toBe("Block Ada?");
  });

  it("keeps strings, numbers and nested groups as they are", () => {
    const wrapped = isolateCatalog({ a: "x", n: 2, nested: { f: (s: string, k: number) => `${s}:${k}` } });
    expect(wrapped.a).toBe("x");
    expect(wrapped.n).toBe(2);
    expect(wrapped.nested.f(`b${RLO}`, 3)).toBe(`${FSI}b${RLO}${PDF}${PDI}:3`);
  });
});
