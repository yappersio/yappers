// The upload dialog's trim strip, pure (design 2026-11-18 soundboard.md 6.4): the window starts
// as the first eight seconds, never runs longer than `SOUND_CLIP_MAX_MS` nor shorter than
// `SOUND_CLIP_MIN_MS`, and moving one edge past the longest window drags the other along, so
// the window can slide over a long file. The host decodes and trims for real on Save; the
// webview's decode only draws and bounds the strip.

import { SOUND_CLIP_MAX_MS, SOUND_CLIP_MIN_MS } from "../../bridge/soundboardBridge";

export interface TrimWindow {
  startMs: number;
  endMs: number;
}

export type TrimEdge = "start" | "end";

/** How far one arrow press moves an edge, and one with Shift held. */
export const TRIM_STEP_MS = 100;
export const TRIM_BIG_STEP_MS = 1_000;

/** The first `SOUND_CLIP_MAX_MS` of a file `durationMs` long (all of a shorter one). */
export function defaultTrim(durationMs: number): TrimWindow {
  return { startMs: 0, endMs: Math.round(Math.min(durationMs, SOUND_CLIP_MAX_MS)) };
}

/** Whether the file is long enough to keep any window at all. */
export function trimmable(durationMs: number): boolean {
  return durationMs >= SOUND_CLIP_MIN_MS;
}

/** `window` with `edge` moved to `ms`, kept inside the file and within the window's bounds. */
export function moveTrimEdge(
  window: TrimWindow,
  edge: TrimEdge,
  ms: number,
  durationMs: number,
): TrimWindow {
  const total = Math.round(durationMs);
  const at = Math.round(Math.min(Math.max(ms, 0), total));
  if (edge === "start") {
    const startMs = Math.min(at, total - SOUND_CLIP_MIN_MS);
    let endMs = Math.max(window.endMs, startMs + SOUND_CLIP_MIN_MS);
    if (endMs - startMs > SOUND_CLIP_MAX_MS) endMs = startMs + SOUND_CLIP_MAX_MS;
    return { startMs: Math.max(startMs, 0), endMs: Math.min(endMs, total) };
  }
  const endMs = Math.max(at, SOUND_CLIP_MIN_MS);
  let startMs = Math.min(window.startMs, endMs - SOUND_CLIP_MIN_MS);
  if (endMs - startMs > SOUND_CLIP_MAX_MS) startMs = endMs - SOUND_CLIP_MAX_MS;
  return { startMs: Math.max(startMs, 0), endMs: Math.min(endMs, total) };
}

/** Where a key moves `edge` to, or `null` for a key the strip does not take. */
export function trimKeyTarget(
  window: TrimWindow,
  edge: TrimEdge,
  key: string,
  shift: boolean,
  durationMs: number,
): number | null {
  const current = edge === "start" ? window.startMs : window.endMs;
  const step = shift ? TRIM_BIG_STEP_MS : TRIM_STEP_MS;
  switch (key) {
    case "ArrowLeft":
    case "ArrowDown":
      return current - step;
    case "ArrowRight":
    case "ArrowUp":
      return current + step;
    case "PageDown":
      return current - TRIM_BIG_STEP_MS;
    case "PageUp":
      return current + TRIM_BIG_STEP_MS;
    case "Home":
      return 0;
    case "End":
      return durationMs;
    default:
      return null;
  }
}

/**
 * The loudest sample of each of `bars` equal slices of `samples`, `0..1`: the strip's bars. An
 * empty input gives silent bars.
 */
export function waveformPeaks(samples: Float32Array, bars: number): number[] {
  const peaks = new Array<number>(bars).fill(0);
  if (samples.length === 0) return peaks;
  const slice = samples.length / bars;
  for (let bar = 0; bar < bars; bar += 1) {
    const from = Math.floor(bar * slice);
    const to = Math.max(from + 1, Math.floor((bar + 1) * slice));
    let peak = 0;
    for (let index = from; index < to && index < samples.length; index += 1) {
      const value = Math.abs(samples[index]!);
      if (value > peak) peak = value;
    }
    peaks[bar] = Math.min(peak, 1);
  }
  return peaks;
}
