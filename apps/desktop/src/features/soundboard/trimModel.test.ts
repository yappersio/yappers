import { describe, expect, it } from "vitest";

import { isSingleEmoji, validSoundName } from "./SoundUploadDialog";
import { defaultTrim, moveTrimEdge, trimKeyTarget, trimmable, waveformPeaks } from "./trimModel";

describe("the trim window", () => {
  it("starts as the first eight seconds, or all of a shorter file", () => {
    expect(defaultTrim(12_000)).toEqual({ startMs: 0, endMs: 8_000 });
    expect(defaultTrim(1_234)).toEqual({ startMs: 0, endMs: 1_234 });
    expect(trimmable(99)).toBe(false);
  });

  it("drags the other edge along rather than run longer than eight seconds", () => {
    expect(moveTrimEdge({ startMs: 0, endMs: 5_000 }, "start", 2_000, 12_000)).toEqual({ startMs: 2_000, endMs: 5_000 });
    expect(moveTrimEdge({ startMs: 0, endMs: 5_000 }, "end", 9_000, 12_000)).toEqual({ startMs: 1_000, endMs: 9_000 });
    expect(moveTrimEdge({ startMs: 4_000, endMs: 12_000 }, "start", 1_000, 12_000)).toEqual({ startMs: 1_000, endMs: 9_000 });
    expect(moveTrimEdge({ startMs: 0, endMs: 8_000 }, "end", 12_000, 12_000)).toEqual({ startMs: 4_000, endMs: 12_000 });
  });

  it("keeps a five-second window saved before the limit rose", () => {
    expect(moveTrimEdge({ startMs: 0, endMs: 5_000 }, "start", 0, 12_000)).toEqual({ startMs: 0, endMs: 5_000 });
  });

  it("never runs shorter than the shortest clip nor past the file", () => {
    expect(moveTrimEdge({ startMs: 0, endMs: 5_000 }, "start", 5_000, 12_000)).toEqual({ startMs: 5_000, endMs: 5_100 });
    expect(moveTrimEdge({ startMs: 0, endMs: 5_000 }, "start", 20_000, 12_000)).toEqual({ startMs: 11_900, endMs: 12_000 });
    expect(moveTrimEdge({ startMs: 0, endMs: 5_000 }, "end", -50, 12_000)).toEqual({ startMs: 0, endMs: 100 });
  });

  it("moves an edge by keys", () => {
    const window = { startMs: 1_000, endMs: 3_000 };
    expect(trimKeyTarget(window, "start", "ArrowRight", false, 9_000)).toBe(1_100);
    expect(trimKeyTarget(window, "end", "ArrowLeft", true, 9_000)).toBe(2_000);
    expect(trimKeyTarget(window, "end", "End", false, 9_000)).toBe(9_000);
    expect(trimKeyTarget(window, "start", "Enter", false, 9_000)).toBeNull();
  });

  it("draws the loudest sample of each slice", () => {
    expect(waveformPeaks(new Float32Array([0.1, -0.8, 0.2, 0.3]), 2)).toEqual([
      expect.closeTo(0.8, 5),
      expect.closeTo(0.3, 5),
    ]);
    expect(waveformPeaks(new Float32Array(), 3)).toEqual([0, 0, 0]);
  });
});

describe("the upload's name and emoji", () => {
  it("takes 1 to 32 characters of name and one emoji", () => {
    expect(validSoundName("  ")).toBe(false);
    expect(validSoundName("x".repeat(32))).toBe(true);
    expect(validSoundName("x".repeat(33))).toBe(false);
    expect(isSingleEmoji("\u{1F389}")).toBe(true);
    expect(isSingleEmoji("\u{1F468}\u200d\u{1F469}\u200d\u{1F467}")).toBe(true);
    expect(isSingleEmoji("\u{1F1F9}\u{1F1F7}")).toBe(true);
    expect(isSingleEmoji("\u{1F389}\u{1F389}")).toBe(false);
    expect(isSingleEmoji("a")).toBe(false);
  });
});
