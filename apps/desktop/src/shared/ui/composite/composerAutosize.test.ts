import { expect, it } from "vitest";

import { estimateMayClip, fitPlaceholder, wrappedLineCount } from "./composerAutosize";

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

it("counts emoji-only, long URL, CJK, Turkish and mixed RTL text", () => {
  // Family emoji are many code points; the estimate must stay finite and positive, and the
  // field scrolls because the canvas cannot be trusted to match the clusters.
  const emojiLines = wrappedLineCount("👩‍👩‍👧‍👦👩‍👩‍👧‍👦", mono(10), 40);
  expect(emojiLines).toBeGreaterThan(0);
  expect(Number.isFinite(emojiLines)).toBe(true);
  expect(wrappedLineCount(`https://example.com/${"a".repeat(120)}`, mono(10), 100)).toBe(14);
  expect(wrappedLineCount("你好世界你好世界", mono(10), 40)).toBe(2);
  expect(wrappedLineCount("İstanbul'da güzel bir gün", mono(10), 80)).toBe(4);
  expect(wrappedLineCount("مرحبا hello عالم", mono(10), 80)).toBe(3);
});

it("clips only where the estimate is safe", () => {
  expect(estimateMayClip("hello there", 48, 144)).toBe(false);
  expect(estimateMayClip("hello there", 144, 144)).toBe(true);
  expect(estimateMayClip("👩‍👩‍👧‍👦", 48, 144)).toBe(true);
  expect(estimateMayClip("你好世界", 48, 144)).toBe(true);
  expect(estimateMayClip("İstanbul'da güzel bir gün", 48, 144)).toBe(true);
  expect(estimateMayClip("مرحبا hello عالم", 48, 144)).toBe(true);
  expect(estimateMayClip(`https://example.com/${"a".repeat(120)}`, 48, 144)).toBe(true);
});

// The 1024 px Horizon voice view clipped "Message #welcome" mid-glyph to "Message #welcom".
it("ellipsizes a placeholder that does not fit, and leaves one that does", () => {
  const measure = (run: string) => run.length * 8;
  expect(fitPlaceholder("Message #welcome", measure, 200)).toBe("Message #welcome");
  const fitted = fitPlaceholder("Message #welcome", measure, 100);
  expect(fitted).toBe("Message #we…");
  expect(measure(fitted)).toBeLessThanOrEqual(100);
  expect(fitPlaceholder("Message #welcome", measure, 4)).toBe("…");
  expect(fitPlaceholder("Message #welcome", measure, 0)).toBe("Message #welcome");
});
