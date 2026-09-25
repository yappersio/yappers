// HubSlider's pure model (design-system 6.21): ratio/value conversion,
// keyboard deltas and step snapping. The component owns the one permitted
// rAF writer (dragging writes a motion value, then `--p`, once per frame,
// design-system 5.1); this module only computes numbers, never touches the
// DOM or a timer.

export interface SliderConfig {
  readonly min: number;
  readonly max: number;
  readonly step: number;
}

export function sliderClamp(value: number, config: SliderConfig): number {
  return Math.min(config.max, Math.max(config.min, value));
}

/**
 * Snaps to the nearest step anchored at `min`, rounded to the step's own
 * decimal precision (so 0.4 + 0.01 is 0.41, never 0.41000000000000003),
 * then clamped: a snap past `max` never escapes the bounds.
 */
export function sliderSnap(value: number, config: SliderConfig): number {
  if (config.step <= 0) return value;
  const steps = Math.round((value - config.min) / config.step);
  return sliderClamp(roundToStepPrecision(config.min + steps * config.step, config), config);
}

/** Rounds `value` to the decimal places of `step` and `min`, whichever has more. */
export function roundToStepPrecision(value: number, config: { readonly min: number; readonly step: number }): number {
  const places = Math.max(decimalPlaces(config.step), decimalPlaces(config.min));
  return Number(value.toFixed(places));
}

function decimalPlaces(value: number): number {
  if (!Number.isFinite(value) || Number.isInteger(value)) return 0;
  const [mantissa, exponent] = String(value).split("e");
  const fraction = mantissa.split(".")[1]?.length ?? 0;
  return Math.min(20, Math.max(0, fraction - Number(exponent ?? 0)));
}

/** A committed value as a `[0, 1]` ratio along the track (`--p`, `range`'s `scaleX`). */
export function sliderValueToRatio(value: number, config: SliderConfig): number {
  const span = config.max - config.min;
  if (span <= 0) return 0;
  return (sliderClamp(value, config) - config.min) / span;
}

/** A pointer position's `[0, 1]` ratio along the track back into a snapped, clamped value. */
export function sliderRatioToValue(ratio: number, config: SliderConfig): number {
  const clampedRatio = Math.min(1, Math.max(0, ratio));
  return sliderSnap(config.min + clampedRatio * (config.max - config.min), config);
}

/**
 * `PageUp`/`PageDown`: 10% of the track's span in whole steps, and at least
 * one step, so a page move on a coarse slider (span 100, step 30) always
 * moves (design-system 6.21).
 */
export function sliderPageDelta(config: SliderConfig): number {
  const span = config.max - config.min;
  if (config.step <= 0) return span * 0.1;
  const steps = Math.max(1, Math.round((span * 0.1) / config.step));
  return roundToStepPrecision(steps * config.step, { min: 0, step: config.step });
}

export type SliderKeyIntent =
  /** Right/Up/Left/Down: +-1 step, or +-10 steps with Shift. */
  | { readonly kind: "step"; readonly steps: number }
  /** PageUp/PageDown: +-10% of the track's span, at least one step. */
  | { readonly kind: "page"; readonly direction: 1 | -1 }
  | { readonly kind: "min" }
  | { readonly kind: "max" };

/**
 * What a keydown means, independent of the current value: Right/Up is
 * always +1 step and Left/Down always -1 step, regardless of orientation
 * (the caller maps physical arrow keys to these before calling in, since
 * that mapping also depends on `dir` for horizontal sliders); Shift
 * multiplies a step by 10, PageUp/PageDown move 10% of the span, Home/End
 * clamp to the bounds. Returns `null` for a key the slider does not handle.
 */
export function sliderKeyIntent(key: string, shiftKey: boolean): SliderKeyIntent | null {
  switch (key) {
    case "ArrowRight":
    case "ArrowUp":
      return { kind: "step", steps: shiftKey ? 10 : 1 };
    case "ArrowLeft":
    case "ArrowDown":
      return { kind: "step", steps: shiftKey ? -10 : -1 };
    case "PageUp":
      return { kind: "page", direction: 1 };
    case "PageDown":
      return { kind: "page", direction: -1 };
    case "Home":
      return { kind: "min" };
    case "End":
      return { kind: "max" };
    default:
      return null;
  }
}

/** Applies a key intent to `value`, clamped and snapped. */
export function sliderApplyKeyIntent(value: number, config: SliderConfig, intent: SliderKeyIntent): number {
  switch (intent.kind) {
    case "min":
      return config.min;
    case "max":
      return config.max;
    case "page":
      return sliderSnap(value + sliderPageDelta(config) * intent.direction, config);
    case "step":
      return sliderSnap(value + intent.steps * config.step, config);
    default:
      return value;
  }
}

/** A localized `aria-valuetext`; `format` renders the unit ("42%", "-6 dB"). */
export function sliderValueText(value: number, format?: (value: number) => string): string {
  return format !== undefined ? format(value) : String(value);
}
