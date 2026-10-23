import { anatomyClass } from "../anatomy";
import { useEffect, useId, useRef, useState, type KeyboardEvent, type MouseEvent, type PointerEvent } from "react";
import { Minus, Plus } from "lucide-react";

import {
  initialNumberFieldState,
  numberFieldDisplayText,
  numberFieldReducer,
  numberFieldRepeatDelayMs,
  type NumberFieldAction,
  type NumberFieldConfig,
  type NumberFieldSeparator,
  type NumberFieldState,
} from "./numberFieldModel";
import { HubIconButton } from "./HubButton";
import { isAppShortcutChord } from "./toolbarModel";

export interface HubNumberFieldProps {
  value: number;
  min: number;
  max: number;
  step?: number;
  unit?: string;
  format?: (value: number) => string;
  onCommit(value: number): void;
  decrementLabel: string;
  incrementLabel: string;
  /** The out-of-range message, e.g. "Between {min} and {max}" (design-system 6.14). */
  rangeMessage?: string;
  label?: string;
  disabled?: boolean;
  className?: string;
  /** The locale's decimal separator; the caller derives it from its own `useI18n()` (default "."). */
  decimalSeparator?: NumberFieldSeparator;
  /** `HubField`'s wiring, forwarded to the spinbutton input. */
  id?: string;
  "aria-labelledby"?: string;
  "aria-describedby"?: string;
  "aria-invalid"?: boolean;
  "aria-required"?: boolean;
}

const REPEAT_STEPS_PER_PAGE = 10;

/**
 * A stepped numeric input (design-system 6.14): typing is free and parsed
 * only on commit (Enter, or the field losing focus), Up/Down step by one,
 * PageUp/PageDown by ten, Home/End jump to the bounds, Escape reverts.
 * Native `type="number"` is banned (design-system 6.2); this is a
 * `type="text"` `role="spinbutton"` instead. The range message has a
 * reserved slot and becomes the input's description while the draft is out
 * of range; it is never a live region (errors are announced on submit by the
 * owner, 6.10).
 */
export function HubNumberField({
  value,
  min,
  max,
  step = 1,
  unit,
  format,
  onCommit,
  decrementLabel,
  incrementLabel,
  rangeMessage,
  label,
  disabled = false,
  className,
  decimalSeparator = ".",
  id: idProp,
  "aria-labelledby": labelledBy,
  "aria-describedby": describedByProp,
  "aria-invalid": invalidProp,
  "aria-required": required,
}: HubNumberFieldProps) {
  const config: NumberFieldConfig = { min, max, step, decimalSeparator };
  const [state, setRenderedState] = useState(() => initialNumberFieldState(value));
  // The latest state, readable from the hold-to-repeat timer between renders.
  const stateRef = useRef(state);
  const committedRef = useRef(value);
  const generatedId = useId();
  const messageId = useId();
  const inputId = idProp ?? generatedId;

  const setState = (next: NumberFieldState) => {
    stateRef.current = next;
    setRenderedState(next);
  };

  // A committed value arriving from outside (the store, after `onCommit`
  // round-trips) replaces the display only while the field is not mid-edit.
  useEffect(() => {
    committedRef.current = value;
    if (stateRef.current.draft === null && stateRef.current.value !== value) {
      stateRef.current = initialNumberFieldState(value);
      setRenderedState(stateRef.current);
    }
  }, [value]);

  const apply = (action: NumberFieldAction): NumberFieldState => {
    const next = numberFieldReducer(stateRef.current, action, config);
    setState(next);
    return next;
  };
  const commitIfChanged = (next: NumberFieldState) => {
    if (next.draft !== null || next.value === committedRef.current) return;
    committedRef.current = next.value;
    onCommit(next.value);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (isAppShortcutChord(event)) return; // the app's own shortcuts (design-system 8.4)
    const action = keyAction(event.key);
    if (action === null) return;
    if (event.key === "Escape") {
      if (stateRef.current.draft === null) return;
      event.preventDefault();
    } else if (event.key !== "Enter") {
      event.preventDefault();
    }
    commitIfChanged(apply(action));
  };

  // One step from the latest state; whether another step could still move.
  const stepFrom = (direction: 1 | -1) => {
    const before = stateRef.current.value;
    const after = apply({ type: "step", direction }).value;
    return after !== before && after > min && after < max;
  };
  const commitLatest = () => commitIfChanged(stateRef.current);
  const decrement = useHoldToRepeat({ step: () => stepFrom(-1), commit: commitLatest });
  const increment = useHoldToRepeat({ step: () => stepFrom(1), commit: commitLatest });

  const outOfRange =
    state.draft !== null &&
    (() => {
      const parsed = Number(state.draft.replace(decimalSeparator, "."));
      return Number.isFinite(parsed) && (parsed < min || parsed > max);
    })();
  const showRange = outOfRange && rangeMessage !== undefined;
  const describedBy = [showRange ? messageId : undefined, describedByProp].filter(
    (id): id is string => id !== undefined,
  );
  const shownValue = state.value;
  const inputRef = useRef<HTMLInputElement>(null);
  // A press anywhere on the field (not on a stepper) focuses the number, as on a text field.
  const focusFromControl = (event: PointerEvent<HTMLSpanElement>) => {
    const target = event.target as HTMLElement;
    if (disabled || target === inputRef.current || target.closest("button") !== null) return;
    event.preventDefault();
    inputRef.current?.focus();
  };

  return (
    <span
      className={anatomyClass("number-field", "control", ["hub-number-field", className].filter(Boolean).join(" "))}
      data-scope="number-field"
      data-part="control"
      data-disabled={disabled ? "" : undefined}
      data-invalid={outOfRange || invalidProp === true ? "" : undefined}
      onPointerDown={focusFromControl}
    >
      <HubIconButton label={decrementLabel} size="sm" tabIndex={-1} disabled={disabled || shownValue <= min} {...decrement}>
        <Minus aria-hidden="true" size={14} />
      </HubIconButton>
      <input
        ref={inputRef}
        id={inputId}
        type="text"
        inputMode={step % 1 === 0 ? "numeric" : "decimal"}
        role="spinbutton"
        data-scope="number-field"
        data-part="input"
        data-type="body"
        data-numeric=""
        aria-label={labelledBy === undefined ? label : undefined}
        aria-labelledby={labelledBy}
        aria-describedby={describedBy.length > 0 ? describedBy.join(" ") : undefined}
        aria-required={required}
        aria-valuenow={shownValue}
        aria-valuemin={min}
        aria-valuemax={max}
        aria-valuetext={unit === undefined ? undefined : `${format?.(shownValue) ?? shownValue} ${unit}`}
        aria-invalid={outOfRange || invalidProp === true ? true : undefined}
        autoComplete="off"
        autoCapitalize="off"
        spellCheck={false}
        disabled={disabled}
        value={numberFieldDisplayText(state, config, format)}
        onChange={(event) => setState(numberFieldReducer(stateRef.current, { type: "type", text: event.target.value }, config))}
        onBlur={() => commitIfChanged(apply({ type: "commit" }))}
        onKeyDown={handleKeyDown} className="hub-has-scope hub-scope-number-field hub-has-part hub-part-input"
      />
      {unit !== undefined && (
        <span data-scope="number-field" data-part="unit" data-type="caption" className="hub-has-scope hub-scope-number-field hub-has-part hub-part-unit">
          {unit}
        </span>
      )}
      <HubIconButton label={incrementLabel} size="sm" tabIndex={-1} disabled={disabled || shownValue >= max} {...increment}>
        <Plus aria-hidden="true" size={14} />
      </HubIconButton>
      <span id={messageId} data-scope="number-field" data-part="message" data-type="caption" className="hub-has-scope hub-scope-number-field hub-has-part hub-part-message">
        {showRange ? rangeMessage : null}
      </span>
    </span>
  );
}

/** The reducer action a key maps to (design-system 6.14), or `null` for a key the field leaves alone. */
function keyAction(key: string): NumberFieldAction | null {
  switch (key) {
    case "ArrowUp":
      return { type: "step", direction: 1 };
    case "ArrowDown":
      return { type: "step", direction: -1 };
    case "PageUp":
      return { type: "step", direction: 1, steps: REPEAT_STEPS_PER_PAGE };
    case "PageDown":
      return { type: "step", direction: -1, steps: REPEAT_STEPS_PER_PAGE };
    case "Home":
      return { type: "home" };
    case "End":
      return { type: "end" };
    case "Enter":
      return { type: "commit" };
    case "Escape":
      return { type: "revert" };
    default:
      return null;
  }
}

interface HoldToRepeatOptions {
  /** Applies one step from the latest state; returns whether a further step could still move the value. */
  step(): boolean;
  /** Commits the latest value once, when the press ends. */
  commit(): void;
}

/**
 * Press-and-hold repeat (design-system 6.14: after 400ms, every 60ms,
 * accelerating past 10 repeats), timed by `numberFieldRepeatDelayMs`. The
 * press steps once at once, then again on every scheduled repeat, each from
 * the latest state. The value commits once, when the press ends; reaching a
 * bound ends it too, since the button then disables itself and its release
 * may never arrive. Pointer capture keeps the
 * release in view; `preventDefault` on pointerdown keeps focus on the input
 * (these buttons are `tabIndex={-1}`). A click without a pointer press (an
 * assistive technology's activation) steps and commits at once.
 */
function useHoldToRepeat({ step, commit }: HoldToRepeatOptions) {
  const handle = useRef<ReturnType<typeof setTimeout> | null>(null);
  const repeatCount = useRef(0);
  const pressing = useRef(false);
  const latest = useRef({ step, commit });
  latest.current = { step, commit };

  useEffect(
    () => () => {
      if (handle.current !== null) clearTimeout(handle.current);
    },
    [],
  );

  const cancelTimer = () => {
    if (handle.current !== null) clearTimeout(handle.current);
    handle.current = null;
    repeatCount.current = 0;
  };
  const end = () => {
    if (!pressing.current) return;
    pressing.current = false;
    cancelTimer();
    latest.current.commit();
  };
  const scheduleNext = () => {
    handle.current = setTimeout(() => {
      handle.current = null;
      repeatCount.current += 1;
      if (latest.current.step()) scheduleNext();
      else end();
    }, numberFieldRepeatDelayMs(repeatCount.current));
  };

  return {
    onPointerDown: (event: PointerEvent<HTMLButtonElement>) => {
      if (event.button !== 0) return;
      event.preventDefault();
      event.currentTarget.setPointerCapture(event.pointerId);
      cancelTimer();
      pressing.current = true;
      if (latest.current.step()) scheduleNext();
      else end();
    },
    onPointerUp: end,
    onPointerCancel: end,
    onLostPointerCapture: end,
    onClick: (event: MouseEvent<HTMLButtonElement>) => {
      if (event.detail !== 0 || pressing.current) return;
      latest.current.step();
      latest.current.commit();
    },
  };
}
