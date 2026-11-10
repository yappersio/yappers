import { expect, it } from "vitest";

import { wrappedLineCount } from "./composerAutosize";

const mono = (character: number) => (run: string) => run.length * character;

it("wraps at spaces and counts each paragraph", () => {
  expect(wrappedLineCount("", mono(10), 50)).toBe(1);
  expect(wrappedLineCount("hello", mono(10), 50)).toBe(1);
  expect(wrappedLineCount("hello world", mono(10), 50)).toBe(2);
  expect(wrappedLineCount("one\ntwo", mono(10), 50)).toBe(2);
  expect(wrappedLineCount("one\r\ntwo", mono(10), 50)).toBe(2);
  expect(wrappedLineCount("one\n\ntwo", mono(10), 50)).toBe(3);
});

it("breaks a word only when the word alone is wider than the field", () => {
  expect(wrappedLineCount("aaaaaaaa", mono(10), 50)).toBe(2);
  expect(wrappedLineCount("aaa bbb", mono(10), 40)).toBe(2);
  expect(wrappedLineCount("aaa b", mono(10), 50)).toBe(1);
  expect(wrappedLineCount("hello", mono(10), 0)).toBe(0);
});
