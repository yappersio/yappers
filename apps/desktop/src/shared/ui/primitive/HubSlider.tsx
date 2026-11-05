import { anatomyClass } from "../anatomy";
import { useEffect, useId, useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent } from "react";

import {
  sliderApplyKeyIntent,
  sliderKeyIntent,
  sliderRatioToValue,
  sliderValueText,
  sliderValueToRatio,
  type SliderConfig,
} from "./sliderModel";
import { isAppShortcutChord } from "./toolbarModel";

/** The keys a menu keeps for moving between its rows, which a slider row leaves alone. */
const MENU_KEYS: ReadonlySet<string> = new Set(["ArrowUp", "ArrowDown", "Home", "End"]);

export interface HubSliderProps {
  value: number;
  min: number;
  max: number;
  step?: number;
  format?: (value: number) => string;
  onValueChange?(value: number): void;
  onValueCommit?(value: number): void;
  /** An optional live level behind the range (the voice-activity threshold), `0..1`, at up to 30 Hz. */
  meter?: number;
  label: string;
  disabled?: boolean;
  orientation?: "horizontal" | "vertical";
  className?: string;
  /**
   * The slider is one row of a menu (`HubMenu`): its thumb is the row the
   * arrow keys move focus to, so Up, Down, Home and End stay with the menu
   * (the value moves with Left, Right, PageUp and PageDown), and the menu
   * hears when the row gains and loses focus.
   */
  menuRow?: { id: string; onFocus(): void; onBlur(): void };
}

/**
 * design-system 6.21: dragging writes `--p` directly on `range` and `thumb`
 * once per animation frame (one of the three permitted rAF writers,
 * design-system 5.1) -- no React commit while the pointer moves;
 * `onValueChange` is throttled to that same one-per-frame cadence and
 * `onValueCommit` fires once, on release or on a committing key.
 */
export function HubSlider({
  value,
  min,
  max,
  step = 1,
  format,
  onValueChange,
  onValueCommit,
  meter,
  label,
  disabled = false,
  orientation = "horizontal",
  className,
  menuRow,
}: HubSliderProps) {
  const config: SliderConfig = { min, max, step };
  const controlRef = useRef<HTMLSpanElement>(null);
  const rangeRef = useRef<HTMLSpanElement>(null);
  const thumbRef = useRef<HTMLSpanElement>(null);
  const rafHandle = useRef<number | null>(null);
  const draggingRef = useRef(false);
  const latestRatio = useRef(0);
  // The last value this drag reported through onValueChange.
  const lastEmitted = useRef(value);
  const [dragValue, setDragValue] = useState<number | null>(null);
  const [focused, setFocused] = useState(false);
  const id = useId();
  const thumbId = menuRow?.id ?? `${id}-thumb`;

  const displayValue = dragValue ?? value;
  const ratio = sliderValueToRatio(displayValue, config);

  const writeRatio = (r: number) => {
    rangeRef.current?.style.setProperty("--p", String(r));
    thumbRef.current?.style.setProperty("--p", String(r));
  };

  // Outside a drag, the committed value's ratio is the single source of
  // truth for the custom property too (kept in sync on every render, not a
  // per-frame write).
  useEffect(() => {
    if (!draggingRef.current) writeRatio(ratio);
  }, [ratio]);

  useEffect(
    () => () => {
      if (rafHandle.current !== null) cancelAnimationFrame(rafHandle.current);
    },
    [],
  );

  const setFromClientPosition = (clientX: number, clientY: number) => {
    const el = controlRef.current;
    if (el === null) return;
    const rect = el.getBoundingClientRect();
    const raw =
      orientation === "horizontal"
        ? (clientX - rect.left) / Math.max(1, rect.width)
        : 1 - (clientY - rect.top) / Math.max(1, rect.height);
    latestRatio.current = Math.min(1, Math.max(0, raw));
    if (rafHandle.current !== null) return;
    rafHandle.current = requestAnimationFrame(() => {
      rafHandle.current = null;
      writeRatio(latestRatio.current);
      const next = sliderRatioToValue(latestRatio.current, config);
      setDragValue(next);
      if (next === lastEmitted.current) return;
      lastEmitted.current = next;
      onValueChange?.(next);
    });
  };

  const handlePointerDown = (event: PointerEvent<HTMLSpanElement>) => {
    if (disabled) return;
    draggingRef.current = true;
    lastEmitted.current = value;
    event.currentTarget.setPointerCapture(event.pointerId);
    thumbRef.current?.focus();
    setFromClientPosition(event.clientX, event.clientY);
  };
  const handlePointerMove = (event: PointerEvent<HTMLSpanElement>) => {
    if (!draggingRef.current) return;
    setFromClientPosition(event.clientX, event.clientY);
  };
  // The release commits the pointer's final position, even when its last
  // move (or a press and release inside one frame) never reached a frame.
  const endDrag = () => {
    if (!draggingRef.current) return;
    draggingRef.current = false;
    if (rafHandle.current !== null) {
      cancelAnimationFrame(rafHandle.current);
      rafHandle.current = null;
    }
    const finalValue = sliderRatioToValue(latestRatio.current, config);
    writeRatio(sliderValueToRatio(finalValue, config));
    setDragValue(null);
    if (finalValue !== lastEmitted.current) {
      lastEmitted.current = finalValue;
      onValueChange?.(finalValue);
    }
    onValueCommit?.(finalValue);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLSpanElement>) => {
    if (disabled || isAppShortcutChord(event)) return; // the app's own shortcuts (design-system 8.4)
    if (menuRow !== undefined && MENU_KEYS.has(event.key)) return;
    const intent = sliderKeyIntent(event.key, event.shiftKey);
    if (intent === null) return;
    event.preventDefault();
    const next = sliderApplyKeyIntent(value, config, intent);
    if (next === value) return;
    onValueChange?.(next);
    onValueCommit?.(next);
  };

  const valueText = sliderValueText(displayValue, format);
  const showBubble = focused || draggingRef.current || dragValue !== null;

  return (
    <span
      className={anatomyClass("slider", "root", ["hub-slider", className].filter(Boolean).join(" "))}
      data-scope="slider"
      data-part="root"
      data-orientation={orientation}
      data-disabled={disabled ? "" : undefined}
    >
      <span id={`${id}-label`} data-scope="slider" data-part="label" data-type="row-title" className="hub-has-scope hub-scope-slider hub-has-part hub-part-label">
        {label}
      </span>
      {/* The thumb's aria-valuetext carries the value; the visible output is
          aria-hidden so it is not a second, live copy of it. */}
      <output htmlFor={thumbId} aria-hidden="true" data-scope="slider" data-part="value" data-numeric="" className="hub-has-scope hub-scope-slider hub-has-part hub-part-value">
        {valueText}
      </output>
      <span
        ref={controlRef}
        data-scope="slider"
        data-part="control"
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={endDrag}
        onPointerCancel={endDrag} className="hub-has-scope hub-scope-slider hub-has-part hub-part-control"
      >
        <span data-scope="slider" data-part="track" className="hub-has-scope hub-scope-slider hub-has-part hub-part-track">
          {meter !== undefined && (
            <span data-scope="slider" data-part="meter" style={{ "--p": Math.min(1, Math.max(0, meter)) } as CSSProperties} className="hub-has-scope hub-scope-slider hub-has-part hub-part-meter" />
          )}
          <span ref={rangeRef} data-scope="slider" data-part="range" style={{ "--p": ratio } as CSSProperties} className="hub-has-scope hub-scope-slider hub-has-part hub-part-range" />
        </span>
        <span
          id={thumbId}
          ref={thumbRef}
          role="slider"
          tabIndex={disabled || menuRow !== undefined ? -1 : 0}
          data-menu-row={menuRow === undefined ? undefined : ""}
          aria-labelledby={`${id}-label`}
          aria-valuenow={displayValue}
          aria-valuemin={min}
          aria-valuemax={max}
          aria-valuetext={valueText}
          aria-orientation={orientation}
          aria-disabled={disabled || undefined}
          data-scope="slider"
          data-part="thumb"
          style={{ "--p": ratio } as CSSProperties}
          onKeyDown={handleKeyDown}
          onFocus={() => {
            setFocused(true);
            menuRow?.onFocus();
          }}
          onBlur={() => {
            setFocused(false);
            menuRow?.onBlur();
          }} className="hub-has-scope hub-scope-slider hub-has-part hub-part-thumb"
        >
          {showBubble && (
            <span data-scope="slider" data-part="tooltip" aria-hidden="true" className="hub-has-scope hub-scope-slider hub-has-part hub-part-tooltip">
              {valueText}
            </span>
          )}
        </span>
      </span>
    </span>
  );
}
