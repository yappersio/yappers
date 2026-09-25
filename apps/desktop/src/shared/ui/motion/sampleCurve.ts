// Sampled curves (design-system 5.3.3 T11): a scene's easing that CSS cannot
// name (a spring, a per-segment curve) becomes a 33-offset keyframe list, so
// the compositor runs it as plain linear interpolation between samples.

/** Offsets of a sampled keyframe list. */
export const CURVE_SAMPLES = 33;

/** `fn` at `samples` evenly spaced points of [0, 1], both ends included. */
export function sampleCurve(fn: (t: number) => number, samples = CURVE_SAMPLES): number[] {
  const count = Math.max(2, Math.floor(samples));
  const values: number[] = [];
  for (let index = 0; index < count; index += 1) values.push(fn(index / (count - 1)));
  return values;
}

/**
 * Keyframes interpolating `from` to `to` along sampled progress values
 * (`sampleCurve`): each keyframe is `frame(value)` at its evenly spaced
 * offset, so the timing function between keyframes stays linear.
 */
export function curveKeyframes(values: readonly number[], frame: (value: number) => Keyframe): Keyframe[] {
  const last = Math.max(1, values.length - 1);
  return values.map((value, index) => ({ ...frame(value), offset: index / last }));
}

/** A CSS `cubic-bezier(x1, y1, x2, y2)` as a progress function (Newton, then bisection). */
export function cubicBezier(x1: number, y1: number, x2: number, y2: number): (t: number) => number {
  const cx = 3 * x1;
  const bx = 3 * (x2 - x1) - cx;
  const ax = 1 - cx - bx;
  const cy = 3 * y1;
  const by = 3 * (y2 - y1) - cy;
  const ay = 1 - cy - by;
  const sampleX = (s: number) => ((ax * s + bx) * s + cx) * s;
  const sampleY = (s: number) => ((ay * s + by) * s + cy) * s;
  const slopeX = (s: number) => (3 * ax * s + 2 * bx) * s + cx;
  const solve = (x: number): number => {
    let s = x;
    for (let step = 0; step < 8; step += 1) {
      const error = sampleX(s) - x;
      if (Math.abs(error) < 1e-6) return s;
      const slope = slopeX(s);
      if (Math.abs(slope) < 1e-6) break;
      s -= error / slope;
    }
    let low = 0;
    let high = 1;
    s = x;
    while (high - low > 1e-6) {
      if (sampleX(s) < x) low = s;
      else high = s;
      s = (low + high) / 2;
    }
    return s;
  };
  return (t) => (t <= 0 ? 0 : t >= 1 ? 1 : sampleY(solve(t)));
}
