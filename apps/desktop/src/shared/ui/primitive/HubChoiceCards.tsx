import { useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { motion } from "motion/react";

import { useIndicatorTransition } from "./HubSegmented";
import { HubSpinner } from "./HubSpinner";

export interface HubChoiceCardOption {
  value: string;
  label: ReactNode;
  description?: ReactNode;
  /** Art or a static miniature (the experience picker's live preview). */
  preview?: ReactNode;
  /** A reserved tag slot (the picker's "Day"/"Night" tags); always rendered, empty when unused, so it never moves the card's text. */
  tag?: ReactNode;
  /** Set by the caller while this option's change is still preparing; the card shows a spinner after 300ms (design-system 6.19). */
  busy?: boolean;
  disabled?: boolean;
}

export interface HubChoiceCardsProps {
  legend: string;
  options: readonly HubChoiceCardOption[];
  value: string | null;
  onValueChange(value: string): void;
  /** Heavy previews (art, a portal) apply after this debounce, so arrowing across cards never restyles every one of them (design-system 6.19). Default 150ms. */
  debounceMs?: number;
  message?: ReactNode;
  disabled?: boolean;
  className?: string;
}

// design-system 6.19: after 300ms a still-preparing card shows its spinner.
const CARD_BUSY_APPEAR_DELAY_MS = 300;
const DEFAULT_DEBOUNCE_MS = 150;

/**
 * A radio group of preview cards (design-system 6.19), used for "Pick your
 * experience" and similar heavy-preview choices. Built on native radios (APG
 * behavior for Tab and the arrow keys for free); Home and End are added on
 * top, guarded so Alt/Ctrl/Meta combinations -- the app's own shortcuts --
 * are left alone. The one shared selection frame moves with `layoutId`
 * (`motion/react`), never a re-mounted element, so nothing shifts.
 */
export function HubChoiceCards({
  legend,
  options,
  value,
  onValueChange,
  debounceMs = DEFAULT_DEBOUNCE_MS,
  message,
  disabled = false,
  className,
}: HubChoiceCardsProps) {
  const name = useId();
  const frameId = useId();
  const messageId = useId();
  const debounceHandle = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [pendingValue, setPendingValue] = useState<string | null>(null);
  const displayValue = pendingValue ?? value;

  useEffect(
    () => () => {
      if (debounceHandle.current !== null) clearTimeout(debounceHandle.current);
    },
    [],
  );

  const commit = (next: string) => {
    setPendingValue(next);
    if (debounceHandle.current !== null) clearTimeout(debounceHandle.current);
    debounceHandle.current = setTimeout(() => {
      debounceHandle.current = null;
      setPendingValue(null);
      onValueChange(next);
    }, debounceMs);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLFieldSetElement>) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return; // the app's own shortcuts (design-system 8.4)
    if (event.key !== "Home" && event.key !== "End") return;
    const enabled = options.filter((option) => !(disabled || option.disabled === true));
    if (enabled.length === 0) return;
    event.preventDefault();
    const target = event.key === "Home" ? enabled[0] : enabled[enabled.length - 1];
    commit(target.value);
    const root = event.currentTarget;
    const input = root.querySelector<HTMLInputElement>(`input[value="${cssEscape(target.value)}"]`);
    input?.focus();
  };

  return (
    <fieldset
      className={["hub-choice-cards", className].filter(Boolean).join(" ")}
      data-scope="choice-cards"
      data-part="root"
      onKeyDown={handleKeyDown}
    >
      <legend data-scope="choice-cards" data-part="label" data-type="body">
        {legend}
      </legend>
      <div data-scope="choice-cards" data-part="items">
        {options.map((option) => (
          <ChoiceCard
            key={option.value}
            option={option}
            name={name}
            frameId={frameId}
            checked={displayValue === option.value}
            disabled={disabled}
            messageId={message !== undefined ? messageId : undefined}
            onChecked={() => commit(option.value)}
          />
        ))}
      </div>
      {message !== undefined && (
        <div id={messageId} data-scope="choice-cards" data-part="message" data-type="caption">
          {message}
        </div>
      )}
    </fieldset>
  );
}

function ChoiceCard({
  option,
  name,
  frameId,
  checked,
  disabled,
  messageId,
  onChecked,
}: {
  option: HubChoiceCardOption;
  name: string;
  frameId: string;
  checked: boolean;
  disabled: boolean;
  /** The group message's id, part of every card's description. */
  messageId: string | undefined;
  onChecked(): void;
}) {
  const itemDisabled = disabled || option.disabled === true;
  const showBusy = useDelayedCardBusy(option.busy === true);
  const indicatorTransition = useIndicatorTransition();
  const labelId = useId();
  const descriptionId = useId();

  return (
    <label
      data-scope="choice-cards"
      data-part="item"
      data-state={checked ? "checked" : "unchecked"}
      data-disabled={itemDisabled ? "" : undefined}
      data-busy={showBusy ? "" : undefined}
    >
      <input
        type="radio"
        name={name}
        value={option.value}
        checked={checked}
        disabled={itemDisabled}
        // The accessible name is the label alone; the description is the
        // accessible *description*, never concatenated into the name.
        aria-labelledby={labelId}
        aria-describedby={
          [option.description !== undefined ? descriptionId : undefined, messageId]
            .filter((id): id is string => id !== undefined)
            .join(" ") || undefined
        }
        data-scope="choice-cards"
        data-part="item-input"
        onChange={onChecked}
      />
      {option.preview !== undefined && (
        <span data-scope="choice-cards" data-part="item-preview" aria-hidden="true">
          {option.preview}
        </span>
      )}
      <span data-scope="choice-cards" data-part="item-tag">
        {option.tag}
      </span>
      <span id={labelId} data-scope="choice-cards" data-part="item-label" data-type="body">
        {option.label}
      </span>
      {option.description !== undefined && (
        <span id={descriptionId} data-scope="choice-cards" data-part="item-description" data-type="caption">
          {option.description}
        </span>
      )}
      <span data-scope="choice-cards" data-part="item-indicator" aria-hidden="true">
        {showBusy && <HubSpinner size={12} />}
      </span>
      {checked && (
        <motion.span
          layoutId={`choice-cards:${frameId}:selection`}
          data-scope="choice-cards"
          data-part="selection"
          aria-hidden="true"
          transition={indicatorTransition}
        />
      )}
    </label>
  );
}

/** `true` from 300ms after `busy` turns true, design-system 6.19. */
function useDelayedCardBusy(busy: boolean): boolean {
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    if (!busy) {
      setVisible(false);
      return;
    }
    const timer = setTimeout(() => setVisible(true), CARD_BUSY_APPEAR_DELAY_MS);
    return () => clearTimeout(timer);
  }, [busy]);
  return visible;
}

/** A minimal `CSS.escape` fallback (attribute-selector safe values only; option values are ids/enum-like). */
function cssEscape(value: string): string {
  return typeof CSS !== "undefined" && typeof CSS.escape === "function" ? CSS.escape(value) : value.replace(/["\\]/g, "\\$&");
}
