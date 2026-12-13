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
