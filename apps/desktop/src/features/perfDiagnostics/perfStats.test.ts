import { describe, expect, it } from "vitest";

import {
  estimateBudget,
  frameStats,
  isDropped,
  median,
  percentile,
  perfReport,
  WORST_STEPS,
  type StepSample,
} from "./perfStats";

function sample(look: string, step: string, intervals: number[], extra: Partial<StepSample> = {}): StepSample {
  return { look, step, outcome: "measured", intervals, wallMs: 200, longFrames: { count: 0, totalMs: 0 }, ...extra };
}

describe("median and percentile", () => {
  it("take the middle and the nearest rank", () => {
    expect(median([])).toBe(0);
    expect(median([3, 1, 2])).toBe(2);
    expect(median([4, 1, 3, 2])).toBe(2.5);
    const values = Array.from({ length: 100 }, (_, index) => index + 1);
    expect(percentile(values, 0.95)).toBe(95);
    expect(percentile(values, 1)).toBe(100);
    expect(percentile([7], 0.95)).toBe(7);
    expect(percentile([], 0.95)).toBe(0);
  });
});

describe("estimateBudget", () => {
  it("snaps an idle median to the display's rate", () => {
    expect(estimateBudget([16.6, 16.8, 16.7, 16.7]).hz).toBe(60);
    expect(estimateBudget([8.4, 8.3, 8.3, 8.4]).hz).toBe(120);
    expect(estimateBudget([11.1, 11.2, 11.0]).hz).toBe(90);
    expect(estimateBudget([6.9, 6.95, 6.94]).hz).toBe(144);
  });

  it("keeps a rate near no common one, ignores a stray long frame and assumes 60 Hz without frames", () => {
    expect(estimateBudget([18.2, 18.2, 18.2]).hz).toBe(55);
    expect(estimateBudget([16.7, 16.7, 16.7, 120]).hz).toBe(60);
    expect(estimateBudget([])).toEqual({ hz: 60, budgetMs: 1000 / 60 });
  });
});

describe("frameStats", () => {
  it("counts a frame over one and a half budgets as dropped", () => {
    const budget = 1000 / 60;
    expect(isDropped(25, budget)).toBe(false);
    expect(isDropped(25.1, budget)).toBe(true);
    const stats = frameStats([16.7, 16.7, 33.4, 16.7, 50], budget);
    expect(stats).toEqual({ count: 5, medianMs: 16.7, p95Ms: 50, maxMs: 50, dropped: 2 });
  });

  it("judges a 120 Hz display against its own budget", () => {
    expect(frameStats([8.3, 16.7, 8.3], 1000 / 120).dropped).toBe(1);
  });
});

describe("perfReport", () => {
  const budget = estimateBudget([16.7]);
  const samples: StepSample[] = [
    sample("sky-light", "home", [16.7, 16.7, 16.7, 16.7]),
    sample("pixel-light", "home", [16.7, 50, 50, 50], { longFrames: { count: 2, totalMs: 130 } }),
    sample("pixel-light", "panel-open", [], { outcome: "skipped" }),
    sample("sky-light", "messages", [16.7, 33.4, 16.7, 16.7], { outcome: "timedOut", wallMs: 5000 }),
  ];
  const report = perfReport([["version", "0.0.1"], ["long frames", "longtask"]], budget, samples);
  const lines = report.split("\n");

  it("puts the header first, then the looks and the steps worst first", () => {
    expect(lines[0]).toBe("Yappers motion report");
    expect(lines).toContain("version: 0.0.1");
    const looks = lines.indexOf("Per look (worst first)");
    expect(lines[looks + 2]).toMatch(/^pixel-light\s+4\s+50\.0\s+50\.0\s+3 \(75\.0%\)\s+2 \/ 130 ms$/u);
    expect(lines[looks + 3]).toMatch(/^sky-light\s+8\s+16\.7/u);
    const worst = lines.indexOf("Worst 3 steps");
    expect(lines[worst + 2]).toMatch(/^pixel-light\/home\s/u);
    expect(lines[worst + 3]).toMatch(/^sky-light\/messages\s.*5000 \(timeout\)$/u);
    expect(lines[worst + 4]).toMatch(/^sky-light\/home\s/u);
  });

  it("lists a skipped step only in the full list, in the order the steps ran", () => {
    const all = lines.indexOf("All steps");
    expect(lines.slice(all + 2, all + 6).map((line) => line.split(/\s+/u)[0])).toEqual([
      "sky-light/home", "pixel-light/home", "pixel-light/panel-open", "sky-light/messages",
    ]);
    expect(lines[all + 4]).toMatch(/^pixel-light\/panel-open\s+skipped$/u);
    expect(report.slice(0, report.indexOf("All steps"))).not.toContain("panel-open");
  });

  it("says n/a for long frames where the engine reports none", () => {
    const webkit = perfReport([], budget, [sample("lens-dark", "home", [16.7], { longFrames: null })]);
    expect(webkit).toMatch(/^lens-dark\s+1\s+16\.7\s+16\.7\s+0 \(0\.0%\)\s+n\/a$/mu);
  });

  it("lists at most the worst fifteen steps", () => {
    const many = Array.from({ length: 20 }, (_, index) => sample("sky-light", `step-${index}`, [16.7]));
    const text = perfReport([], budget, many);
    expect(text).toContain(`Worst ${WORST_STEPS} steps`);
  });
});
