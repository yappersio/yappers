import { describe, expect, it } from "vitest";

import { fnv1a32 } from "./seed";
import {
  SPACE_CODE_STORAGE_KEY,
  baseSpaceCode,
  createSpaceCodeMemory,
  nameNumber,
  spaceCode,
  spaceCodes,
  type SpaceCodesOptions,
} from "./spaceCode";

const NO_MEMORY: SpaceCodesOptions = { memory: null };

/** A `Storage` over a plain map, so each test has its own device memory. */
function memoryStorage(): Storage {
  const items = new Map<string, string>();
  return {
    get length() {
      return items.size;
    },
    clear: () => items.clear(),
    getItem: (key) => items.get(key) ?? null,
    key: (index) => [...items.keys()][index] ?? null,
    removeItem: (key) => void items.delete(key),
    setItem: (key, value) => void items.set(key, value),
  };
}

/** An id hashing before every id of `ids`, so it would be assigned first without memory. */
function idHashingFirst(prefix: string, ids: readonly string[]): string {
  for (let index = 0; index < 10_000; index += 1) {
    const id = `${prefix}-${index}`;
    if (fnv1a32(id) < Math.min(...ids.map((other) => fnv1a32(other)))) return id;
  }
  throw new Error("no id hashes first");
}

describe("Space codes (design-system 11.3)", () => {
  it("derives the documented examples", () => {
    expect(baseSpaceCode("Tokyo")).toBe("TKY");
    expect(baseSpaceCode("Istanbul")).toBe("IST");
    expect(baseSpaceCode("Night Shift")).toBe("NSH");
    expect(baseSpaceCode("Field Lab")).toBe("FLB");
    expect(baseSpaceCode("Aile")).toBe("ALE");
  });

  it("uses letters only and ignores punctuation, digits and emoji", () => {
    expect(baseSpaceCode("  night-shift 2026 \u{1F319}")).toBe("NSH");
    expect(baseSpaceCode("42")).toBe("");
  });

  it("uppercases in the name's own language, not the UI locale", () => {
    expect(baseSpaceCode("izmir \u015fubesi")).toBe("\u0130\u015eB");
    expect(spaceCode("izmir \u015fubesi", "tr", new Set())).toBe("\u0130\u015eB");
    expect(baseSpaceCode("iris")).toBe("IRS");
  });

  it("never grows past three characters when a capital expands", () => {
    expect(baseSpaceCode("A\u00dfmann", "de")).toBe("ASM");
    expect(baseSpaceCode("\ufb01eld lab", "en")).toHaveLength(3);
    expect(spaceCode("A\u00dfmann", "de", new Set(["ASM"]))).toBe("AS2");
  });

  it("pads a short code with the next letters", () => {
    expect(baseSpaceCode("Ai")).toBe("AI");
    expect(baseSpaceCode("Oya")).toBe("OYA");
  });

  it("replaces the last letter with a digit 2 to 9 when the code is taken", () => {
    expect(spaceCode("Tokyo", "en", new Set(["TKY"]))).toBe("TK2");
    expect(spaceCode("Tokyo", "en", new Set(["TKY", "TK2"]))).toBe("TK3");
  });

  it("reads the name's own number: its last run of digits, at most two", () => {
    expect(nameNumber("Crowd Space 12")).toBe("12");
    expect(nameNumber("Team 7")).toBe("7");
    expect(nameNumber("Room 2024")).toBe("24");
    expect(nameNumber("v2 build 07")).toBe("07");
    expect(nameNumber("Tokyo")).toBe("");
    expect(nameNumber("Room 2024", 1)).toBe("4");
  });

  it("resolves a taken code with the name's own number first", () => {
    expect(spaceCode("Crowd Space 12", "en", new Set(["CSP"]))).toBe("C12");
    expect(spaceCode("Team 7", "en", new Set(["TME"]))).toBe("TM7");
    expect(spaceCode("Team 7", "en", new Set(["TME", "TM7"]))).toBe("TM2");
    expect(spaceCode("Crowd Space 12", "en", new Set())).toBe("CSP");
  });

  it("falls back to two digits 10 to 99 once 2 to 9 are taken", () => {
    const taken = new Set(["TKY", ...[2, 3, 4, 5, 6, 7, 8, 9].map((digit) => `TK${digit}`)]);
    expect(spaceCode("Tokyo", "en", taken)).toBe("T10");
    taken.add("T10");
    expect(spaceCode("Tokyo", "en", taken)).toBe("T11");
  });

  it("gives 27 Spaces named Crowd Space N 27 different codes", () => {
    const spaces = Array.from({ length: 27 }, (_, index) => ({
      id: `crowd-${index + 1}`,
      name: `Crowd Space ${index + 1}`,
    }));
    const codes = spaceCodes(spaces, NO_MEMORY);
    expect(new Set(codes.values()).size).toBe(27);
    for (const code of codes.values()) expect([...code]).toHaveLength(3);
    const numbered = spaces.filter((space) => codes.get(space.id) !== "CSP");
    for (const space of numbered) {
      const own = `${space.name.split(" ").pop()}`;
      expect(codes.get(space.id)).toBe(own.length === 2 ? `C${own}` : `CS${own}`);
    }
    expect(spaceCodes([...spaces].reverse(), NO_MEMORY)).toEqual(codes);
  });

  it("resolves collisions in fnv1a32(spaceId) order, never in list order", () => {
    const spaces = [
      { id: "b-space", name: "Tokyo" },
      { id: "a-space", name: "Tokyo Kyoto" },
      { id: "c-space", name: "Tokyo" },
    ];
    const codes = spaceCodes(spaces, NO_MEMORY);
    expect(spaceCodes([...spaces].reverse(), NO_MEMORY)).toEqual(codes);
    const [first] = spaces
      .filter((space) => space.name === "Tokyo")
      .sort((a, b) => fnv1a32(a.id) - fnv1a32(b.id));
    expect(codes.get(first.id)).toBe("TKY");
    expect(new Set(codes.values()).size).toBe(3);
  });

  it("gives names without letters their digits, else letters from the id, and never an empty code", () => {
    const codes = spaceCodes(
      [
        { id: "s1", name: "2024" },
        { id: "s2", name: "42" },
        { id: "s3", name: "7" },
        { id: "e1", name: "\u{1F3AE}\u{1F3AE}" },
        { id: "x1", name: "" },
        { id: "x2", name: "   " },
      ],
      NO_MEMORY,
    );
    expect(codes.get("s1")).toBe("202");
    expect(codes.get("s2")).toBe("42");
    expect(codes.get("s3")).toBe("7");
    for (const id of ["e1", "x1", "x2"]) expect(codes.get(id)).toMatch(/^[A-Z]{3}$/);
    expect(new Set(codes.values()).size).toBe(6);
  });

  it("keeps short bases unique (X, X2 ...; GO, GO2 ... G10)", () => {
    const one = spaceCodes(
      [
        { id: "a1", name: "X" },
        { id: "a2", name: "x" },
        { id: "a3", name: "X!" },
      ],
      NO_MEMORY,
    );
    expect(new Set(one.values()).size).toBe(3);
    const two = spaceCodes(
      Array.from({ length: 12 }, (_, index) => ({ id: `g${index}`, name: "Go" })),
      NO_MEMORY,
    );
    expect(new Set(two.values()).size).toBe(12);
    expect([...two.values()]).toEqual(expect.arrayContaining(["GO", "GO2", "GO9", "G10", "G11"]));
  });

  it("handles more than 99 collisions", () => {
    const codes = spaceCodes(
      Array.from({ length: 150 }, (_, index) => ({ id: `m${index}`, name: "Tokyo" })),
      NO_MEMORY,
    );
    expect(new Set(codes.values()).size).toBe(150);
    for (const code of codes.values()) expect([...code]).toHaveLength(3);
  });

  it("makes two-character codes for Night's badges", () => {
    const codes = spaceCodes(
      [
        { id: "t", name: "Tokyo Crew" },
        { id: "i", name: "Istanbul" },
        { id: "h", name: "Yappers Dev" },
      ],
      { ...NO_MEMORY, length: 2 },
    );
    expect([...codes.values()]).toEqual(["TC", "IS", "HD"]);
    const crowded = spaceCodes(
      Array.from({ length: 40 }, (_, index) => ({ id: `c${index}`, name: "Tokyo" })),
      { ...NO_MEMORY, length: 2 },
    );
    expect(new Set(crowded.values()).size).toBe(40);
    for (const code of crowded.values()) expect([...code]).toHaveLength(2);
  });

  it("never changes the code of an existing Space when another is added", () => {
    const storage = memoryStorage();
    const memory = createSpaceCodeMemory(() => storage);
    const before = [
      { id: "night-1", name: "Night Shift" },
      { id: "north-2", name: "North Shore" },
    ];
    const first = spaceCodes(before, { memory });
    const extra = idHashingFirst("new", before.map((space) => space.id));
    const after = spaceCodes([...before, { id: extra, name: "Nash" }], { memory });
    for (const space of before) expect(after.get(space.id)).toBe(first.get(space.id));
    expect(new Set(after.values()).size).toBe(3);
    const stored = JSON.parse(storage.getItem(SPACE_CODE_STORAGE_KEY) ?? "{}") as Record<string, Record<string, [string, string]>>;
    expect(stored["3"][extra][1]).toBe(after.get(extra));
  });

  it("keeps numbered Spaces' codes when the unnumbered name joins, across a reload", () => {
    const storage = memoryStorage();
    const spaces = [
      { id: "c12", name: "Crowd Space 12" },
      { id: "c13", name: "Crowd Space 13" },
    ];
    const first = spaceCodes(spaces, { memory: createSpaceCodeMemory(() => storage) });
    const extra = idHashingFirst("z", spaces.map((space) => space.id));
    const again = spaceCodes([...spaces, { id: extra, name: "Crowd Space" }], {
      memory: createSpaceCodeMemory(() => storage),
    });
    for (const space of spaces) expect(again.get(space.id)).toBe(first.get(space.id));
  });

  it("recodes a renamed Space and keeps the others", () => {
    const storage = memoryStorage();
    const memory = createSpaceCodeMemory(() => storage);
    spaceCodes(
      [
        { id: "a", name: "Tokyo" },
        { id: "b", name: "Field Lab" },
      ],
      { memory },
    );
    const renamed = spaceCodes(
      [
        { id: "a", name: "Berlin" },
        { id: "b", name: "Field Lab" },
      ],
      { memory },
    );
    expect(renamed.get("a")).toBe("BRL");
    expect(renamed.get("b")).toBe("FLB");
  });

  it("ignores a broken stored document", () => {
    const storage = memoryStorage();
    storage.setItem(SPACE_CODE_STORAGE_KEY, "{not json");
    const codes = spaceCodes([{ id: "a", name: "Tokyo" }], { memory: createSpaceCodeMemory(() => storage) });
    expect(codes.get("a")).toBe("TKY");
  });
});
