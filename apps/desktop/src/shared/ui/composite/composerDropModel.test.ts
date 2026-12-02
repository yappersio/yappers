import { describe, expect, it } from "vitest";

import {
  clampCharacters,
  dragHasFiles,
  dragHasText,
  droppedComposerText,
  droppedText,
  insertDroppedText,
} from "./composerDropModel";

function data(values: Record<string, string>, types: string[] = Object.keys(values)) {
  return {
    types,
    getData: (type: string) => values[type] ?? "",
  };
}

describe("what a drag carries", () => {
  it("tells files and text apart from the types a dragover may read", () => {
    expect(dragHasFiles({ types: ["Files", "text/plain"] })).toBe(true);
    expect(dragHasFiles({ types: ["text/plain"] })).toBe(false);
    expect(dragHasText({ types: ["text/plain"] })).toBe(true);
    expect(dragHasText({ types: ["text/uri-list"] })).toBe(true);
    expect(dragHasText({ types: ["Files"] })).toBe(false);
  });

  it("takes text/plain as it is", () => {
    expect(droppedText(data({ "text/plain": "hello\nworld", "text/uri-list": "https://example.test" })))
      .toBe("hello\nworld");
  });

  it("takes text/uri-list as its lines, without comments or blanks", () => {
    expect(droppedText(data({
      "text/uri-list": "# a comment\r\nhttps://one.test\r\n\r\nhttps://two.test\n",
    }))).toBe("https://one.test\nhttps://two.test");
  });

  it("is empty when the drag carries neither", () => {
    expect(droppedText(data({}))).toBe("");
    expect(droppedText(data({ "text/uri-list": "# only a comment" }))).toBe("");
  });
});

describe("what a composer takes from a drop", () => {
  it("keeps the files behaviour when files come with text", () => {
    expect(droppedComposerText({ files: [{}], ...data({ "text/plain": "report.pdf" }) })).toBeNull();
  });

  it("takes the text when there are no files", () => {
    expect(droppedComposerText({ files: [], ...data({ "text/plain": "hello" }) })).toBe("hello");
  });

  it("takes nothing from an empty drop", () => {
    expect(droppedComposerText({ files: [], ...data({}) })).toBeNull();
  });
});

describe("a text dropped into a draft", () => {
  it("goes in at the caret, and the caret follows it", () => {
    expect(insertDroppedText("hello world", "brave ", 6, 6)).toEqual({
      value: "hello brave world",
      caret: 12,
    });
  });

  it("replaces the selection", () => {
    expect(insertDroppedText("hello world", "there", 6, 11)).toEqual({
      value: "hello there",
      caret: 11,
    });
  });

  it("appends when no caret position is given", () => {
    expect(insertDroppedText("hello", " world", 5, 5)).toEqual({ value: "hello world", caret: 11 });
  });

  it("clamps a selection that no longer fits the value", () => {
    expect(insertDroppedText("abc", "X", 10, 20)).toEqual({ value: "abcX", caret: 4 });
    expect(insertDroppedText("abc", "X", -5, 1)).toEqual({ value: "Xbc", caret: 1 });
    expect(insertDroppedText("abc", "X", 2, 1)).toEqual({ value: "abXc", caret: 3 });
  });

  it("ignores empty text", () => {
    expect(insertDroppedText("hello", "", 1, 1)).toBeNull();
  });

  it("respects the character limit, never splitting a character", () => {
    expect(insertDroppedText("abc", "def", 3, 3, 5)).toEqual({ value: "abcde", caret: 5 });
    // An emoji is one character, two UTF-16 units.
    expect(insertDroppedText("abc", "\u{1F600}\u{1F601}", 3, 3, 4)).toEqual({
      value: "abc\u{1F600}",
      caret: 5,
    });
    // The selection's own characters are room again.
    expect(insertDroppedText("abcd", "XY", 1, 3, 4)).toEqual({ value: "aXYd", caret: 3 });
  });

  it("takes nothing when the draft is already at the limit", () => {
    expect(insertDroppedText("abcd", "X", 4, 4, 4)).toBeNull();
    expect(insertDroppedText("abcd", "X", 0, 0, 0)).toBeNull();
  });

  it("cuts to whole characters", () => {
    expect(clampCharacters("a\u{1F600}b", 2)).toBe("a\u{1F600}");
    expect(clampCharacters("abc", 0)).toBe("");
  });
});
