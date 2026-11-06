import { describe, expect, it } from "vitest";

import type { ScopedWordFilterRule } from "../../bridge/scopedWordFilterBridge";
import {
  addEntries,
  canDeleteHeld,
  entriesText,
  entryBytes,
  entryKey,
  entryLabelProblem,
  groupEntries,
  highlightMatches,
  holdDaysValid,
  parseEntryLabels,
  presetAction,
  removedByRule,
  removeEntry,
  sameRule,
  timeLeft,
  withPreset,
} from "./wordFilterModel";

const EMPTY: ScopedWordFilterRule = { entries: [], presets: [], holdDays: 7 };

const RULE: ScopedWordFilterRule = {
  entries: [
    { text: "spam", matchMode: "word", action: "block" },
    { text: "salak", matchMode: "prefix", action: "hold" },
    { text: "follow4follow", matchMode: "word", action: "mask" },
  ],
  presets: [{ list: "english", action: "mask" }],
  holdDays: 7,
};

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

describe("what a word may be", () => {
  it.each([
    ["spam", null],
    ["salak*", null],
    ["  spam  ", null],
    ["hello world", null],
    ["\u00e7\u0131kar", null],
    ["4chan", null],
    ["12345", null],
    ["salak *", null],
  ])("takes %s", (label, problem) => expect(entryLabelProblem(label)).toBe(problem));

  it.each([
    ["", "empty"],
    ["   ", "empty"],
    ["*", "empty"],
    ["sp*am", "star"],
    ["*spam", "star"],
    ["spam**", "star"],
    ["spam\u0007", "control"],
    ["!!!", "no_letter"],
    ["--- *", "no_letter"],
    ["a".repeat(65), "too_long"],
    // 33 two-byte letters are 66 bytes: the limit counts bytes, not characters.
    ["\u0131".repeat(33), "too_long"],
  ] as const)("refuses %j as %s", (label, problem) => expect(entryLabelProblem(label)).toBe(problem));

  it("takes a word of exactly 64 bytes, and counts bytes rather than characters", () => {
    expect(entryLabelProblem("a".repeat(64))).toBeNull();
    expect(entryLabelProblem("\u0131".repeat(32))).toBeNull();
    expect(entryBytes("\u0131")).toBe(2);
    expect(entryBytes("abc")).toBe(3);
    // The star of a prefix entry is not part of the 64 bytes.
    expect(entryLabelProblem(`${"a".repeat(64)}*`)).toBeNull();
  });

  it("splits typed words at commas, semicolons and line breaks", () => {
    expect(parseEntryLabels("spam, salak*;buy now\nfoo\r\n,,  ,bar")).toEqual([
      "spam",
      "salak*",
      "buy now",
      "foo",
      "bar",
    ]);
    expect(parseEntryLabels("  ")).toEqual([]);
  });

  it("folds case and compatibility forms for the same word, and tells a word from a prefix", () => {
    expect(entryKey({ text: "SPAM", matchMode: "word" })).toBe(entryKey({ text: "spam", matchMode: "word" }));
    expect(entryKey({ text: "\uff53pam", matchMode: "word" })).toBe(entryKey({ text: "spam", matchMode: "word" }));
    expect(entryKey({ text: "spam", matchMode: "prefix" })).not.toBe(entryKey({ text: "spam", matchMode: "word" }));
  });
});

describe("adding words", () => {
  it("adds every word to the end of the list with the chosen action, a star making a prefix entry", () => {
    const outcome = addEntries(EMPTY, ["spam", "salak*", "buy now"], "hold");
    expect(outcome.added).toBe(3);
    expect(outcome.failures).toEqual([]);
    expect(outcome.rule.entries).toEqual([
      { text: "spam", matchMode: "word", action: "hold" },
      { text: "salak", matchMode: "prefix", action: "hold" },
      { text: "buy now", matchMode: "word", action: "hold" },
    ]);
    // The rule it was given is not changed.
    expect(EMPTY.entries).toEqual([]);
  });

  it("leaves out what cannot be used, each with its reason, and still adds the rest", () => {
    const outcome = addEntries(RULE, ["fresh", "sp*am", "SPAM", "!!!", "salak*", "salak", "fresh"], "mask");
    expect(outcome.added).toBe(2);
    expect(outcome.failures).toEqual([
      { label: "sp*am", problem: "star" },
      { label: "SPAM", problem: "duplicate" },
      { label: "!!!", problem: "no_letter" },
      { label: "salak*", problem: "duplicate" },
      { label: "fresh", problem: "duplicate" },
    ]);
    expect(outcome.rule.entries.map((entry) => entry.text)).toEqual([
      "spam",
      "salak",
      "follow4follow",
      "fresh",
      "salak",
    ]);
    // A word and a prefix of it are two entries; the second `salak` is the word, not the prefix.
    expect(outcome.rule.entries.at(-1)).toEqual({ text: "salak", matchMode: "word", action: "mask" });
  });

  it("does not add a listed word again under another action", () => {
    const outcome = addEntries(RULE, ["spam"], "mask");
    expect(outcome.added).toBe(0);
    expect(outcome.failures).toEqual([{ label: "spam", problem: "duplicate" }]);
  });

  it("stops at 1,000 words and says so for the rest", () => {
    const full: ScopedWordFilterRule = {
      ...EMPTY,
      entries: Array.from({ length: 999 }, (_, index) => ({
        text: `word${index}`,
        matchMode: "word" as const,
        action: "mask" as const,
      })),
    };
    const outcome = addEntries(full, ["one", "two", "three"], "hold");
    expect(outcome.added).toBe(1);
    expect(outcome.rule.entries).toHaveLength(1_000);
    expect(outcome.failures).toEqual([
      { label: "two", problem: "limit" },
      { label: "three", problem: "limit" },
    ]);
  });
});

describe("editing a rule", () => {
  it("removes the word at a place", () => {
    expect(removeEntry(RULE, 1).entries.map((entry) => entry.text)).toEqual(["spam", "follow4follow"]);
    expect(removeEntry(RULE, 9)).toEqual(RULE);
  });

  it("switches a built-in list on with an action, changes it and turns it off, keeping the order", () => {
    const both = withPreset(withPreset(EMPTY, "turkish", "block"), "english", "hold");
    expect(both.presets).toEqual([
      { list: "english", action: "hold" },
      { list: "turkish", action: "block" },
    ]);
    expect(presetAction(both, "english")).toBe("hold");
    expect(withPreset(both, "english", "mask").presets[0]).toEqual({ list: "english", action: "mask" });
    expect(withPreset(both, "english", null).presets).toEqual([{ list: "turkish", action: "block" }]);
    expect(presetAction(withPreset(both, "english", null), "english")).toBeNull();
  });

  it("admits only a whole number of days from 1 to 90", () => {
    for (const days of [1, 7, 90]) expect(holdDaysValid(days)).toBe(true);
    for (const days of [0, -1, 91, 2.5, Number.NaN]) expect(holdDaysValid(days)).toBe(false);
  });
});

describe("what differs from the saved rule", () => {
  it("compares words in order, actions, lists and days", () => {
    expect(sameRule(RULE, structuredClone(RULE))).toBe(true);
    expect(sameRule(RULE, { ...RULE, holdDays: 8 })).toBe(false);
    expect(sameRule(RULE, removeEntry(RULE, 0))).toBe(false);
    expect(sameRule(RULE, withPreset(RULE, "english", "hold"))).toBe(false);
    expect(sameRule(RULE, withPreset(RULE, "turkish", "mask"))).toBe(false);
    expect(sameRule(RULE, { ...RULE, entries: [...RULE.entries].reverse() })).toBe(false);
    const [first, ...others] = RULE.entries;
    const changedAction = { ...RULE, entries: [{ ...first!, action: "mask" as const }, ...others] };
    expect(sameRule(RULE, changedAction)).toBe(false);
  });

  it("counts what a save would stop filtering: words gone and lists off, not words added or moved", () => {
    expect(removedByRule(RULE, RULE)).toEqual({ words: 0, lists: 0 });
    expect(removedByRule(RULE, removeEntry(RULE, 0))).toEqual({ words: 1, lists: 0 });
    expect(removedByRule(RULE, EMPTY)).toEqual({ words: 3, lists: 1 });
    expect(removedByRule(RULE, withPreset(RULE, "english", null))).toEqual({ words: 0, lists: 1 });
    expect(removedByRule(RULE, addEntries(RULE, ["new"], "block").rule)).toEqual({ words: 0, lists: 0 });
    // A word that only changes its action is still filtered.
    const [head, second, mask] = RULE.entries;
    const stricter = { ...RULE, entries: [{ ...mask!, action: "block" as const }, head!, second!] };
    expect(removedByRule(RULE, stricter)).toEqual({ words: 0, lists: 0 });
  });

  it("groups the words by action, each with its place in the list", () => {
    const groups = groupEntries(RULE);
    expect(groups.block.map(({ entry, index }) => [entry.text, index])).toEqual([["spam", 0]]);
    expect(groups.hold.map(({ entry, index }) => [entry.text, index])).toEqual([["salak", 1]]);
    expect(groups.mask.map(({ entry, index }) => [entry.text, index])).toEqual([["follow4follow", 2]]);
    expect(groupEntries(EMPTY)).toEqual({ mask: [], hold: [], block: [] });
  });
});

describe("how long a held message waits", () => {
  const now = 1_000_000_000;

  it("names the largest whole unit and never rounds up", () => {
    expect(timeLeft(now + 6 * DAY + 5 * HOUR, now)).toEqual({ unit: "days", count: 6 });
    expect(timeLeft(now + DAY, now)).toEqual({ unit: "days", count: 1 });
    expect(timeLeft(now + DAY - 1, now)).toEqual({ unit: "hours", count: 23 });
    expect(timeLeft(now + 5 * HOUR + 59 * MINUTE, now)).toEqual({ unit: "hours", count: 5 });
    expect(timeLeft(now + HOUR - 1, now)).toEqual({ unit: "minutes", count: 59 });
    expect(timeLeft(now + 2 * MINUTE + 30_000, now)).toEqual({ unit: "minutes", count: 2 });
    expect(timeLeft(now + MINUTE - 1, now)).toEqual({ unit: "soon", count: 0 });
    expect(timeLeft(now + 1, now)).toEqual({ unit: "soon", count: 0 });
  });

  it("is expired at the moment it runs out and after", () => {
    expect(timeLeft(now, now)).toEqual({ unit: "expired", count: 0 });
    expect(timeLeft(now - 1, now)).toEqual({ unit: "expired", count: 0 });
  });

  it("lists the entries that held it, and lets its author or a deleter delete it", () => {
    expect(entriesText(["casino", "salak*"])).toBe("casino, salak*");
    expect(canDeleteHeld("a", "a", false)).toBe(true);
    expect(canDeleteHeld("a", "b", false)).toBe(false);
    expect(canDeleteHeld("a", "b", true)).toBe(true);
  });
});

describe("the matched words in a held message", () => {
  it("marks a word the entry names, whatever its case, and keeps the text around it", () => {
    expect(highlightMatches("Buy CASINO now", ["casino"])).toEqual([
      { text: "Buy ", hit: false },
      { text: "CASINO", hit: true },
      { text: " now", hit: false },
    ]);
  });

  it("marks a whole word for a word entry and the start of a word for a prefix entry", () => {
    expect(highlightMatches("casinos", ["casino"])).toEqual([{ text: "casinos", hit: false }]);
    expect(highlightMatches("casinos open", ["casino*"])).toEqual([
      { text: "casinos", hit: true },
      { text: " open", hit: false },
    ]);
  });

  it("finds a word through diacritics and repeated letters, as the filter does", () => {
    expect(highlightMatches("Sıksss işte", ["siks"])[0]).toEqual({ text: "Sıksss", hit: true });
    expect(highlightMatches("café", ["cafe"])).toEqual([{ text: "café", hit: true }]);
  });

  it("marks every match and returns the text whole when nothing matches", () => {
    expect(highlightMatches("spam eggs spam", ["spam"]).filter((segment) => segment.hit)).toHaveLength(2);
    expect(highlightMatches("hello", ["spam"])).toEqual([{ text: "hello", hit: false }]);
    expect(highlightMatches("hello", [])).toEqual([{ text: "hello", hit: false }]);
    expect(highlightMatches("", ["spam"])).toEqual([]);
  });
});
