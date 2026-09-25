import { describe, expect, it } from "vitest";

import {
  EMPTY_TYPEAHEAD,
  SELECT_PAGE_SIZE,
  TYPEAHEAD_RESET_MS,
  closedSelectKey,
  firstEnabled,
  lastEnabled,
  openSelectKey,
  startsWithText,
  stepEnabled,
  typeaheadStep,
} from "./selectModel";

const collator = new Intl.Collator("tr", { sensitivity: "base" });
const key = (value: string, alt = false) => ({ key: value, altKey: alt, ctrlKey: false, metaKey: false });

const looks = [
  { label: "Open Sky", disabled: true },
  { label: "Open Sky Dusk" },
  { label: "Night Transit" },
  { label: "Aperture" },
  { label: "\u0130stanbul" },
  { label: "Relay", disabled: true },
];

describe("select navigation", () => {
  it("finds the enabled edges", () => {
    expect(firstEnabled(looks)).toBe(1);
    expect(lastEnabled(looks)).toBe(4);
    expect(firstEnabled([])).toBe(-1);
  });

  it("moves without wrapping and skips disabled options", () => {
    expect(stepEnabled(looks, 1, 1)).toBe(2);
    expect(stepEnabled(looks, 4, 1)).toBe(4);
    expect(stepEnabled(looks, 1, -1)).toBe(1);
    expect(stepEnabled(looks, -1, 1)).toBe(1);
  });

  it("pages by ten and stops at the last enabled option", () => {
    const many = Array.from({ length: 30 }, (_, index) => ({ label: `Option ${index}`, disabled: index === 10 }));
    expect(stepEnabled(many, 0, SELECT_PAGE_SIZE)).toBe(11);
    expect(stepEnabled(many, 25, SELECT_PAGE_SIZE)).toBe(29);
    expect(stepEnabled(many, 5, -SELECT_PAGE_SIZE)).toBe(0);
  });
});

describe("select typeahead", () => {
  it("matches a prefix ignoring case and diacritics in the locale", () => {
    expect(startsWithText("\u0130stanbul", "ist", collator)).toBe(true);
    expect(startsWithText("Aperture", "ape", collator)).toBe(true);
    expect(startsWithText("Aperture", "night", collator)).toBe(false);
  });

  it("grows the buffer within 500 ms and resets after", () => {
    const first = typeaheadStep(looks, EMPTY_TYPEAHEAD, "o", 1_000, -1, collator);
    expect(first.index).toBe(1);
    const second = typeaheadStep(looks, first.typeahead, "p", 1_200, first.index, collator);
    expect(second.typeahead.buffer).toBe("op");
    expect(second.index).toBe(1);
    const later = typeaheadStep(looks, second.typeahead, "n", 1_200 + TYPEAHEAD_RESET_MS + 1, 1, collator);
    expect(later.typeahead.buffer).toBe("n");
    expect(later.index).toBe(2);
  });

  it("cycles when one character repeats and never lands on a disabled option", () => {
    const options = [{ label: "Alpha" }, { label: "Apex", disabled: true }, { label: "Atlas" }];
    const first = typeaheadStep(options, EMPTY_TYPEAHEAD, "a", 0, 0, collator);
    expect(first.index).toBe(2);
    const second = typeaheadStep(options, first.typeahead, "a", 100, first.index, collator);
    expect(second.index).toBe(0);
  });
});

describe("select keys", () => {
  it("opens from closed at the selected option, the first, the last or the typed one", () => {
    expect(closedSelectKey(looks, key("Enter"), 3, EMPTY_TYPEAHEAD, 0, collator).action).toEqual({
      type: "open",
      highlighted: 3,
    });
    expect(closedSelectKey(looks, key("ArrowDown", true), 3, EMPTY_TYPEAHEAD, 0, collator).action).toEqual({
      type: "open",
      highlighted: 3,
    });
    expect(closedSelectKey(looks, key(" "), -1, EMPTY_TYPEAHEAD, 0, collator).action).toEqual({
      type: "open",
      highlighted: 1,
    });
    expect(closedSelectKey(looks, key("ArrowUp"), 3, EMPTY_TYPEAHEAD, 0, collator).action).toEqual({
      type: "open",
      highlighted: 1,
    });
    expect(closedSelectKey(looks, key("End"), 3, EMPTY_TYPEAHEAD, 0, collator).action).toEqual({
      type: "open",
      highlighted: 4,
    });
    expect(closedSelectKey(looks, key("n"), 3, EMPTY_TYPEAHEAD, 0, collator).action).toEqual({
      type: "open",
      highlighted: 2,
    });
  });

  it("never changes the value while closed and ignores other keys", () => {
    const result = closedSelectKey(looks, key("F2"), 3, EMPTY_TYPEAHEAD, 0, collator);
    expect(result.action).toEqual({ type: "none" });
    expect(result.handled).toBe(false);
  });

  it("commits with Enter, Space and Alt+Up, closes with Escape", () => {
    expect(openSelectKey(looks, key("Enter"), 2, EMPTY_TYPEAHEAD, 0, collator).action).toEqual({
      type: "commit",
      index: 2,
      keepKey: false,
    });
    expect(openSelectKey(looks, key(" "), 2, EMPTY_TYPEAHEAD, 0, collator).action.type).toBe("commit");
    expect(openSelectKey(looks, key("ArrowUp", true), 2, EMPTY_TYPEAHEAD, 0, collator).action.type).toBe("commit");
    expect(openSelectKey(looks, key("Escape"), 2, EMPTY_TYPEAHEAD, 0, collator).action).toEqual({ type: "close" });
  });

  it("commits on Tab and keeps its default so focus moves on", () => {
    const result = openSelectKey(looks, key("Tab"), 2, EMPTY_TYPEAHEAD, 0, collator);
    expect(result.action).toEqual({ type: "commit", index: 2, keepKey: true });
    expect(result.handled).toBe(false);
  });

  it("adds Space to a running typeahead instead of committing", () => {
    const typing = { buffer: "open", at: 1_000 };
    const result = openSelectKey(looks, key(" "), 1, typing, 1_100, collator);
    expect(result.action).toEqual({ type: "highlight", highlighted: 1 });
    expect(result.typeahead.buffer).toBe("open ");
  });

  it("never commits a disabled option", () => {
    expect(openSelectKey(looks, key("Enter"), 0, EMPTY_TYPEAHEAD, 0, collator).action).toEqual({ type: "close" });
  });
});
