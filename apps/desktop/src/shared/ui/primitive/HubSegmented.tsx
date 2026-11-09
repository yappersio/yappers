import { anatomyClass, anatomyProps } from "../anatomy";
import { useId, useRef, type HTMLAttributes, type KeyboardEvent, type ReactNode } from "react";
import type { Transition } from "motion/react";

import { isMobileRuntime } from "../../platform/mobileRuntime";
import { MOTION_PRESETS, springTransition } from "../motion/springs";
import { useHubMotion } from "../motion/useHubMotion";
import { HubSelect } from "../overlay/HubSelect";
import { isAppShortcutChord } from "./toolbarModel";
import { INDICATOR_SLIDE_STYLE, useIndicatorSlide } from "./useIndicatorSlide";

/**
 * The M4 indicator slide (design-system 5.2, 8.2 E) shared by every
 * indicator of the primitives (segmented, tabs, choice cards, list rows, nav
 * items): the active experience's snappy spring, or in Pixel City a stepped
 * move (`quantize.hover` steps, 4.7). Values come from the motion profile and
 * P1D's springs module, never inline.
 */
export function useIndicatorTransition(): Transition {
  const { springs, quantize } = useHubMotion();
  if (quantize === null) return springTransition(springs.snappy);
  const steps = quantize.hover;
  return { type: "tween", duration: MOTION_PRESETS.control.duration, ease: (t: number) => Math.floor(t * steps) / steps };
}

/**
 * The indicator element of a group of items, mounted inside the active one so
 * the look's own rules place it; it slides in from the previous item's place
 * (`useIndicatorSlide`) with the transition above. `group` names the set of
 * items it moves within (unique per instance). Not a shared layout: Motion
 * keeps the projection node of every `layoutId` element that unmounts.
 */
export function SlidingIndicator({ group, instant = false, ...attributes }: {
  group: string;
  /** Move in the target's place at once: no FLIP, for a control whose stepped travel reads badly. */
  instant?: boolean;
} & HTMLAttributes<HTMLSpanElement>) {
  const transition = useIndicatorTransition();
  const ref = useIndicatorSlide<HTMLSpanElement>(group, instant ? null : transition);
  return <span ref={ref} style={INDICATOR_SLIDE_STYLE} {...anatomyProps("span", {
...(attributes)
})} />;
}

export interface HubSegmentedOption {
  value: string;
  label: ReactNode;
  icon?: ReactNode;
  disabled?: boolean;
}

export interface HubSegmentedProps {
  options: readonly HubSegmentedOption[];
  value: string;
  onValueChange(value: string): void;
  /** The group's accessible name, when it has no visible `HubField` label. */
  label?: string;
  disabled?: boolean;
  className?: string;
  /**
   * `"select"`: on a phone, a select showing the chosen mode, its options in a sheet, so a settings
   * row keeps it right of its label (F02); segments there need the row's whole width. Names it by
   * `label`.
   */
  phone?: "select";
  /** `HubField`'s wiring, forwarded to the radiogroup. */
  id?: string;
  "aria-labelledby"?: string;
  "aria-describedby"?: string;
  "aria-invalid"?: boolean;
  "aria-required"?: boolean;
}

/**
 * Two to five immediate modes (design-system 6.22): `grid-auto-columns: 1fr`
 * keeps every segment as wide as the widest (Turkish-safe), so the indicator
 * (a `SlidingIndicator`) only ever slides, never resizes.
 */
export function HubSegmented(props: HubSegmentedProps) {
  return props.phone === "select" && isMobileRuntime() ? <SegmentsAsSelect {...props} /> : <Segments {...props} />;
}

function SegmentsAsSelect({
  options,
  value,
  onValueChange,
  label = "",
  disabled,
  id,
  "aria-describedby": describedBy,
  "aria-invalid": invalid,
}: HubSegmentedProps) {
  return (
    <HubSelect
      id={id}
      label={label}
      labelVisibility="hidden"
      value={value}
      placeholder={label}
      options={options.map((option) => ({
        value: option.value,
        label: typeof option.label === "string" ? option.label : option.value,
        labelNode: typeof option.label === "string" ? undefined : option.label,
        leading: option.icon,
        disabled: option.disabled,
      }))}
      disabled={disabled}
      invalid={invalid}
      describedBy={describedBy}
      onValueChange={onValueChange}
    />
  );
}

function Segments({
  options,
  value,
  onValueChange,
  label,
  disabled = false,
  className,
  id,
  "aria-labelledby": labelledBy,
  "aria-describedby": describedBy,
  "aria-invalid": invalid,
  "aria-required": required,
}: HubSegmentedProps) {
  const groupId = useId();
  const rootRef = useRef<HTMLDivElement>(null);

  const enabledIndexes = () => options.flatMap((option, index) => (disabled || option.disabled === true ? [] : [index]));

  const neighbor = (from: number, step: 1 | -1): number | undefined => {
    const enabled = enabledIndexes();
    if (enabled.length === 0) return undefined;
    const position = enabled.indexOf(from);
    const start = position === -1 ? (step === 1 ? -1 : enabled.length) : position;
    return enabled[(start + step + enabled.length) % enabled.length];
  };

  const focusAndSelect = (index: number) => {
    onValueChange(options[index].value);
    rootRef.current?.querySelectorAll<HTMLButtonElement>('[role="radio"]')[index]?.focus();
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    if (isAppShortcutChord(event)) return; // the app's own shortcuts (design-system 8.4)
    let target: number | undefined;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") target = neighbor(index, 1);
    else if (event.key === "ArrowLeft" || event.key === "ArrowUp") target = neighbor(index, -1);
    else if (event.key === "Home") target = enabledIndexes()[0];
    else if (event.key === "End") target = enabledIndexes().at(-1);
    if (target === undefined) return;
    event.preventDefault();
    focusAndSelect(target);
  };

  const checkedIndex = options.findIndex((option) => option.value === value);
  const rovingIndex = checkedIndex !== -1 ? checkedIndex : (enabledIndexes()[0] ?? 0);

  return (
    <div
      ref={rootRef}
      className={anatomyClass("segmented", "root", ["hub-segmented", className].filter(Boolean).join(" "))}
      id={id}
      role="radiogroup"
      aria-label={labelledBy === undefined ? label : undefined}
      aria-labelledby={labelledBy}
      aria-describedby={describedBy}
      aria-invalid={invalid}
      aria-required={required}
      data-scope="segmented"
      data-part="root"
    >
      {options.map((option, index) => {
        const checked = option.value === value;
        const itemDisabled = disabled || option.disabled === true;
        return (
          <button
            key={option.value}
            type="button"
            role="radio"
            aria-checked={checked}
            disabled={itemDisabled}
            tabIndex={index === rovingIndex ? 0 : -1}
            data-scope="segmented"
            data-part="item"
            data-state={checked ? "checked" : "unchecked"}
            onClick={() => onValueChange(option.value)}
            onKeyDown={(event) => handleKeyDown(event, index)} className="hub-has-scope hub-scope-segmented hub-has-part hub-part-item"
          >
            {option.icon !== undefined && (
              <span data-scope="segmented" data-part="item-icon" aria-hidden="true" className="hub-has-scope hub-scope-segmented hub-has-part hub-part-item-icon">
                {option.icon}
              </span>
            )}
            <span data-scope="segmented" data-part="item-label" data-type="body" className="hub-has-scope hub-scope-segmented hub-has-part hub-part-item-label">
              {option.label}
            </span>
            {checked && (
              <SlidingIndicator
                group={`segmented:${groupId}:indicator`}
                data-scope="segmented"
                data-part="indicator"
                aria-hidden="true" className="hub-has-scope hub-scope-segmented hub-has-part hub-part-indicator"
              />
            )}
          </button>
        );
      })}
    </div>
  );
}
