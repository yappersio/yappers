// HubNumberField's pure model (design-system 6.14; plan 7.3 step 10 asks for
// a table-tested, side-effect-free model). Typing is free and parsed with the
// locale's separators only on commit; the value clamps on commit only, never
// while typing, so an in-progress "-" or "12." is never rejected mid-edit.

import { roundToStepPrecision } from "./sliderModel";

export type NumberFieldSeparator = "." | ",";

export interface NumberFieldConfig {
  readonly min: number;
  readonly max: number;
  readonly step: number;
  readonly decimalSeparator: NumberFieldSeparator;
}

export interface NumberFieldState {
  /** The last committed value. */
  readonly value: number;
  /** Raw text while the field has an uncommitted edit; `null` when not editing. */
  readonly draft: string | null;
}

export function initialNumberFieldState(value: number): NumberFieldState {
  return { value, draft: null };
}

/** What the `input` part renders: the draft while editing, else the formatted committed value. */
export function numberFieldDisplayText(
  state: NumberFieldState,
  config: NumberFieldConfig,
  format?: (value: number) => string,
): string {
  if (state.draft !== null) return state.draft;
  return formatNumberFieldValue(state.value, config, format);
}

export function formatNumberFieldValue(
  value: number,
  config: NumberFieldConfig,
  format?: (value: number) => string,
): string {
  const text = format !== undefined ? format(value) : defaultFormatNumber(value);
  return config.decimalSeparator === "," ? text.replace(".", ",") : text;
}

function defaultFormatNumber(value: number): string {
  // Keeps the step's own precision (e.g. step 0.5 keeps one decimal) without
  // trailing floating-point noise (0.1 + 0.2 style artefacts).
  return Number.isInteger(value) ? String(value) : String(Math.round(value * 1e6) / 1e6);
}

/** Parses free-typed text with the locale's decimal separator; `null` when it is not a number yet. */
export function parseNumberFieldInput(text: string, config: NumberFieldConfig): number | null {
  const trimmed = text.trim();
  if (trimmed.length === 0) return null;
  const normalized = config.decimalSeparator === "," ? trimmed.replace(",", ".") : trimmed;
  if (!/^-?\d*\.?\d*$/u.test(normalized) || normalized === "-" || normalized === ".") return null;
  const parsed = Number(normalized);
  return Number.isFinite(parsed) ? parsed : null;
}

export function clampNumberFieldValue(value: number, config: NumberFieldConfig): number {
  return Math.min(config.max, Math.max(config.min, value));
}

/**
 * Snaps `value` to the nearest step, anchored at `min` (so a non-zero min
 * still lands on-step), rounded to the step's decimal precision (three 0.1
 * steps are 0.3), then clamped, so a snap never lands past `max`
 * (design-system 6.14: the value clamps on commit).
 */
export function snapNumberFieldValue(value: number, config: NumberFieldConfig): number {
  const clamped = clampNumberFieldValue(value, config);
  if (config.step <= 0) return clamped;
  const steps = Math.round((clamped - config.min) / config.step);
  return clampNumberFieldValue(roundToStepPrecision(config.min + steps * config.step, config), config);
}

export type NumberFieldAction =
  | { readonly type: "type"; readonly text: string }
  | { readonly type: "step"; readonly direction: 1 | -1; readonly steps?: number }
  | { readonly type: "home" }
  | { readonly type: "end" }
  | { readonly type: "commit" }
  | { readonly type: "revert" };

/**
 * The one reducer every interaction goes through: typing (free, unclamped),
 * Up/Down (`step`, `steps` defaults to 1; PageUp/PageDown pass 10), Home/End
 * (min/max), Enter (`commit`: parses the draft, clamps and snaps it, and
 * ends the edit) and Escape (`revert`: discards the draft).
 */
export function numberFieldReducer(
  state: NumberFieldState,
  action: NumberFieldAction,
  config: NumberFieldConfig,
): NumberFieldState {
  switch (action.type) {
    case "type":
      return { ...state, draft: action.text };
    case "step": {
      const steps = action.steps ?? 1;
      const base = state.draft !== null ? (parseNumberFieldInput(state.draft, config) ?? state.value) : state.value;
      return { value: snapNumberFieldValue(base + action.direction * steps * config.step, config), draft: null };
    }
    case "home":
      return { value: config.min, draft: null };
    case "end":
      return { value: config.max, draft: null };
    case "commit": {
      if (state.draft === null) return state;
      const parsed = parseNumberFieldInput(state.draft, config);
      if (parsed === null) return { ...state, draft: null };
      return { value: snapNumberFieldValue(parsed, config), draft: null };
    }
    case "revert":
      return { ...state, draft: null };
    default:
      return state;
  }
}

/** True once a committed value falls outside [min, max] (should not happen after `commit`, guarded anyway). */
export function isNumberFieldOutOfRange(value: number, config: NumberFieldConfig): boolean {
  return value < config.min || value > config.max;
}

// ---------------------------------------------------------------------------
// Press-and-hold repeat timing for the decrement/increment buttons
// (design-system 6.14: "repeats after 400 ms every 60 ms, accelerating after
// 10 repeats"). Pure functions of the repeat count so the component's own
// timer just calls this on every tick; no timers live here.

const NUMBER_FIELD_REPEAT_INITIAL_DELAY_MS = 400;
const NUMBER_FIELD_REPEAT_INTERVAL_MS = 60;
const NUMBER_FIELD_REPEAT_ACCELERATED_INTERVAL_MS = 20;
const NUMBER_FIELD_REPEAT_ACCELERATE_AFTER = 10;

/** The delay before the *next* repeat, given how many repeats have already fired (0 for the first). */
export function numberFieldRepeatDelayMs(repeatCount: number): number {
  if (repeatCount <= 0) return NUMBER_FIELD_REPEAT_INITIAL_DELAY_MS;
  if (repeatCount < NUMBER_FIELD_REPEAT_ACCELERATE_AFTER) return NUMBER_FIELD_REPEAT_INTERVAL_MS;
  return NUMBER_FIELD_REPEAT_ACCELERATED_INTERVAL_MS;
}
