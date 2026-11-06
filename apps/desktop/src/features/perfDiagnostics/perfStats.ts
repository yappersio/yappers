// The arithmetic of the hidden "/perf-diags" motion report (test 0.0.1, m6), pure: the display's
// frame budget from idle frames, one step's frame statistics, and the plain-text report, worst
// first. `perfTour.ts` takes the samples; nothing here reads the clock or the page.

/** Refresh rates displays run at; an estimate this close to one is that one. */
const COMMON_RATES_HZ = [30, 48, 50, 60, 72, 75, 90, 100, 120, 144, 165, 240] as const;
/** How far (as a fraction) an estimate may sit from a common rate and still be it. */
const SNAP_TOLERANCE = 0.08;
/** A frame longer than this many budgets is a dropped frame. */
export const DROPPED_FACTOR = 1.5;
/** How many of the worst steps the report lists on their own. */
export const WORST_STEPS = 15;

export interface FrameBudget {
  /** Frames per second, snapped to a common rate when one is close. */
  hz: number;
  /** One frame's time, in ms. */
  budgetMs: number;
}

/** Long animation frames (or long tasks) seen during a step; `null` where the engine has none. */
export interface LongFrameTotals {
  count: number;
  totalMs: number;
}

/** One measured step: `<look>/<step>` and what was seen while it ran. */
export interface StepSample {
  look: string;
  step: string;
  /** `skipped`: the step had nothing to act on here (no Space, no side panel). */
  outcome: "measured" | "skipped" | "timedOut";
  /** requestAnimationFrame intervals in ms, in order. */
  intervals: readonly number[];
  /** From the action to the moment it settled, in ms. */
  wallMs: number;
  longFrames: LongFrameTotals | null;
}

export interface FrameStats {
  count: number;
  medianMs: number;
  p95Ms: number;
  maxMs: number;
  dropped: number;
}

function sorted(values: readonly number[]): number[] {
  return [...values].sort((left, right) => left - right);
}

/** The `p` quantile (0 to 1) by nearest rank; 0 for no values. */
export function percentile(values: readonly number[], p: number): number {
  if (values.length === 0) return 0;
  const ordered = sorted(values);
  const rank = Math.ceil(Math.min(1, Math.max(0, p)) * ordered.length);
  return ordered[Math.max(0, rank - 1)]!;
}

/** The middle value (the mean of the two middle ones for an even count); 0 for no values. */
export function median(values: readonly number[]): number {
  if (values.length === 0) return 0;
  const ordered = sorted(values);
  const middle = ordered.length >> 1;
  return ordered.length % 2 === 1 ? ordered[middle]! : (ordered[middle - 1]! + ordered[middle]!) / 2;
}

/**
 * The display's frame budget from idle requestAnimationFrame intervals: the median interval as a
 * rate, snapped to a common refresh rate when it is within 8 % of one (a phone may run at 90 or
 * 120 Hz). No intervals assume 60 Hz.
 */
export function estimateBudget(idleIntervals: readonly number[]): FrameBudget {
  const middle = median(idleIntervals.filter((interval) => interval > 0));
  const raw = middle > 0 ? 1000 / middle : 60;
  const snapped = COMMON_RATES_HZ.find((rate) => Math.abs(raw - rate) / rate <= SNAP_TOLERANCE);
  const hz = snapped ?? Math.round(raw);
  return { hz, budgetMs: 1000 / hz };
}

/** Whether one interval is a dropped frame against `budgetMs`. */
export function isDropped(intervalMs: number, budgetMs: number): boolean {
  return intervalMs > budgetMs * DROPPED_FACTOR;
}

export function frameStats(intervals: readonly number[], budgetMs: number): FrameStats {
  return {
    count: intervals.length,
    medianMs: median(intervals),
    p95Ms: percentile(intervals, 0.95),
    maxMs: intervals.reduce((max, interval) => Math.max(max, interval), 0),
    dropped: intervals.filter((interval) => isDropped(interval, budgetMs)).length,
  };
}

/** Dropped frames as a share of all frames, 0 to 100. */
function droppedPercent(stats: FrameStats): number {
  return stats.count === 0 ? 0 : (stats.dropped / stats.count) * 100;
}

/** Worse first: more dropped frames (as a share), then a longer p95, then a longer worst frame. */
function worseFirst(left: FrameStats, right: FrameStats): number {
  return droppedPercent(right) - droppedPercent(left) || right.p95Ms - left.p95Ms || right.maxMs - left.maxMs;
}

function addLongFrames(total: LongFrameTotals | null, next: LongFrameTotals | null): LongFrameTotals | null {
  if (total === null || next === null) return null;
  return { count: total.count + next.count, totalMs: total.totalMs + next.totalMs };
}

function ms(value: number): string {
  return value.toFixed(1);
}

function longText(totals: LongFrameTotals | null): string {
  return totals === null ? "n/a" : `${totals.count} / ${Math.round(totals.totalMs)} ms`;
}

/** Left-aligned columns, two blanks apart; the first row is the heading. */
function table(rows: readonly (readonly string[])[]): string[] {
  const widths = rows[0]!.map((_, column) => Math.max(...rows.map((row) => row[column]!.length)));
  return rows.map((row) => row.map((cell, column) => cell.padEnd(widths[column]!)).join("  ").trimEnd());
}

const STEP_HEADING = ["step", "frames", "median", "p95", "max", "dropped", "long frames", "settle ms"];

function stepRow(sample: StepSample, budgetMs: number): string[] {
  const label = `${sample.look}/${sample.step}`;
  if (sample.outcome === "skipped") return [label, "skipped", "", "", "", "", "", ""];
  const stats = frameStats(sample.intervals, budgetMs);
  return [
    label,
    String(stats.count),
    ms(stats.medianMs),
    ms(stats.p95Ms),
    ms(stats.maxMs),
    `${stats.dropped} (${droppedPercent(stats).toFixed(0)}%)`,
    longText(sample.longFrames),
    `${Math.round(sample.wallMs)}${sample.outcome === "timedOut" ? " (timeout)" : ""}`,
  ];
}

/**
 * The report: the header lines as `key: value`, then a summary per look, then the `WORST_STEPS`
 * worst steps across every look, then every step in the order it ran. Frame times are in ms
 * against `budget`; a skipped step counts nowhere but the full list.
 */
export function perfReport(
  header: readonly (readonly [string, string])[],
  budget: FrameBudget,
  samples: readonly StepSample[],
): string {
  const measured = samples.filter((sample) => sample.outcome !== "skipped");
  const lines = ["Yappers motion report", ""];
  for (const [key, value] of header) lines.push(`${key}: ${value}`);
  lines.push(`frame budget: ${ms(budget.budgetMs)} ms (${budget.hz} Hz); dropped = longer than ${ms(budget.budgetMs * DROPPED_FACTOR)} ms`);

  const looks = [...new Set(measured.map((sample) => sample.look))].map((look) => {
    const steps = measured.filter((sample) => sample.look === look);
    return {
      look,
      stats: frameStats(steps.flatMap((sample) => sample.intervals), budget.budgetMs),
      longFrames: steps.reduce<LongFrameTotals | null>(
        (total, sample) => addLongFrames(total, sample.longFrames), { count: 0, totalMs: 0 }),
    };
  }).sort((left, right) => worseFirst(left.stats, right.stats));
  lines.push("", "Per look (worst first)", ...table([
    ["look", "frames", "median", "p95", "dropped", "long frames"],
    ...looks.map(({ look, stats, longFrames }) => [
      look, String(stats.count), ms(stats.medianMs), ms(stats.p95Ms),
      `${stats.dropped} (${droppedPercent(stats).toFixed(1)}%)`, longText(longFrames),
    ]),
  ]));

  const worst = [...measured]
    .sort((left, right) => worseFirst(frameStats(left.intervals, budget.budgetMs), frameStats(right.intervals, budget.budgetMs)))
    .slice(0, WORST_STEPS);
  lines.push("", `Worst ${worst.length} steps`, ...table([STEP_HEADING, ...worst.map((sample) => stepRow(sample, budget.budgetMs))]));
  lines.push("", "All steps", ...table([STEP_HEADING, ...samples.map((sample) => stepRow(sample, budget.budgetMs))]));
  return `${lines.join("\n")}\n`;
}
