import { describe, expect, it } from "vitest";

import {
  analyzeSeedInput,
  composeSeedWords,
  eraseSeedRef,
  MAX_SEED_INPUT_BYTES,
  resizeSeedWords,
  SEED_WORD_COUNTS,
  seedEntryFeedback,
  foldSeedWord,
  splitSeedWords,
} from "./seedInput";

describe("seed import input", () => {
  it.each([12, 24])("accepts backend-supported %s-word shape", (count) => {
    const analysis = analyzeSeedInput(words(count));

    expect(analysis.wordCount).toBe(count);
    expect(analysis.supportedWordCount).toBe(true);
    expect(analysis.canSubmit).toBe(true);
  });

  it.each([0, 1, 11, 13, 23, 25])(
    "rejects unsupported %s-word shape",
    (count) => {
      const analysis = analyzeSeedInput(words(count));

      expect(analysis.wordCount).toBe(count);
      expect(analysis.supportedWordCount).toBe(false);
      expect(analysis.canSubmit).toBe(false);
    },
  );

  it("normalizes harmless whitespace without changing word order", () => {
    const analysis = analyzeSeedInput(
      `  ${words(12).replaceAll(" ", " \n\t")}  `,
    );

    expect(analysis.normalized).toBe(words(12));
    expect(analysis.canSubmit).toBe(true);
  });

  it("splits full-phrase paste and recomposes edited cells", () => {
    expect(splitSeedWords("  Alpha \n BETA  gamma ")).toEqual([
      "alpha",
      "beta",
      "gamma",
    ]);
    expect(composeSeedWords(["alpha", "", " beta "])).toBe("alpha beta");
  });

  it.each([
    ["spaces and mixed case", "Abandon ability able about above absent absorb abstract absurd abuse access accident"],
    ["newlines", "abandon\nability\nable\nabout\nabove\nabsent\nabsorb\nabstract\nabsurd\nabuse\naccess\naccident"],
    ["commas", "abandon, ability, able, about, above, absent, absorb, abstract, absurd, abuse, access, accident"],
    ["numbered dots on one line", "1. abandon 2. ability 3. able 4. about 5. above 6. absent 7. absorb 8. abstract 9. absurd 10. abuse 11. access 12. accident"],
    ["numbered lines", "1) ABANDON\n2) Ability\n3) able\n4) about\n5) above\n6) absent\n7) absorb\n8) abstract\n9) absurd\n10) abuse\n11) access\n12) accident"],
    ["bullets", "• abandon\n• ability\n• able\n• about\n• above\n• absent\n• absorb\n• abstract\n• absurd\n• abuse\n• access\n• accident"],
  ])("reads a pasted phrase with %s", (_name, pasted) => {
    expect(splitSeedWords(pasted)).toEqual([
      "abandon", "ability", "able", "about", "above", "absent",
      "absorb", "abstract", "absurd", "abuse", "access", "accident",
    ]);
  });

  it("rejects input beyond backend byte bound", () => {
    const oversized = Array.from(
      { length: 12 },
      () => "x".repeat(MAX_SEED_INPUT_BYTES),
    ).join(" ");
    const analysis = analyzeSeedInput(oversized);

    expect(analysis.supportedWordCount).toBe(true);
    expect(analysis.withinByteLimit).toBe(false);
    expect(analysis.canSubmit).toBe(false);
  });

  it("rejects structurally invalid word cells before backend submission", () => {
    const analysis = analyzeSeedInput(`${words(11)} invalid-word`);

    expect(analysis.structurallyValid).toBe(false);
    expect(analysis.invalidWordIndexes).toEqual([11]);
    expect(analysis.canSubmit).toBe(false);
  });

  it.each([
    "success",
    "abandon",
    "stale result",
    "route change",
    "unmount",
    "flow replacement",
  ])("erases mounted phrase reference on %s", () => {
    const seedRef = { current: words(12) };

    eraseSeedRef(seedRef);

    expect(seedRef.current).toBe("");
  });

  it("offers the phrase lengths the backend restores (G8-01)", () => {
    expect(SEED_WORD_COUNTS.map((count) => analyzeSeedInput(words(count)).supportedWordCount)).toEqual([true, true]);
  });

  it("grows the form to 24 fields keeping the typed words, and shrinks it only when nothing is lost", () => {
    const typed = ["abandon", "ability", ...Array.from({ length: 10 }, () => "")];
    const long = resizeSeedWords(typed, 24);
    expect(long).toHaveLength(24);
    expect(long?.slice(0, 2)).toEqual(["abandon", "ability"]);
    expect(long?.slice(2).every((word) => word === "")).toBe(true);
    expect(resizeSeedWords(long!, 12)).toEqual(typed);
    const filled = [...long!];
    filled[12] = "able";
    expect(resizeSeedWords(filled, 12)).toBeNull();
    expect(resizeSeedWords(filled, 24)).toEqual(filled);
  });
});

describe("Turkish keyboard words (HUNT-recovery-2)", () => {
  it("folds İ, ı and i with a combining dot to i, typed or pasted", () => {
    expect(foldSeedWord("WİNNER")).toBe("winner");
    expect(foldSeedWord("wınner")).toBe("winner");
    expect(foldSeedWord("wi̇nner")).toBe("winner");
    expect(splitSeedWords("LEGAL WİNNER thınk")).toEqual(["legal", "winner", "think"]);
    expect(analyzeSeedInput(splitSeedWords("WİNNER").join(" ")).structurallyValid).toBe(true);
  });

  it("keeps a dot on any other letter invalid", () => {
    expect(foldSeedWord("lėgal")).toBe("lėgal");
  });
});

describe("seed entry feedback (F03: typing is progress)", () => {
  const fields = (...typed: string[]) => [...typed, ...Array.from({ length: 12 - typed.length }, () => "")];
  const feedback = (words: string[], typingIndex: number | null, countChecked: boolean, overflowWordCount = 0) =>
    seedEntryFeedback({ words, typingIndex, countChecked, overflowWordCount });
  const quiet = { invalidWordIndexes: [], countRule: false, wordRule: false };

  it("flags nothing while the first words are typed", () => {
    expect(feedback(fields("riv"), 0, false)).toEqual(quiet);
    expect(feedback(fields("river"), null, false)).toEqual(quiet);
  });

  it("marks a word that cannot be a recovery word once its field is left, not while it is typed", () => {
    const typed = fields("river", "cl0ud");
    expect(feedback(typed, 1, false)).toEqual(quiet);
    expect(feedback(typed, null, false)).toEqual({ invalidWordIndexes: [1], countRule: false, wordRule: true });
  });

  it("states the 12-or-24 rule once checked, unless the count is right", () => {
    expect(feedback(fields("river", "cloud"), null, true).countRule).toBe(true);
    expect(feedback(Array.from({ length: 12 }, () => "river"), null, true)).toEqual(quiet);
    expect(feedback(fields(), null, true)).toEqual(quiet);
  });

  it("states the rule at once when a paste brought more words than the fields hold", () => {
    expect(feedback(Array.from({ length: 24 }, () => "river"), null, false, 3).countRule).toBe(true);
  });
});

function words(count: number): string {
  return Array.from(
    { length: count },
    (_, index) => `restore${String.fromCharCode(97 + index)}`,
  ).join(" ");
}
