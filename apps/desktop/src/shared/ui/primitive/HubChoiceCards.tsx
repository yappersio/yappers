import { anatomyClass } from "../anatomy";
import { useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";

import { SlidingIndicator } from "./HubSegmented";
import { HubSpinner } from "./HubSpinner";

export interface HubChoiceCardOption {
  value: string;
  /** Optional section label; all sections keep one native radio name. */
  group?: string;
  label: ReactNode;
  description?: ReactNode;
  /** Art or a static miniature (the experience picker's live preview). */
  preview?: ReactNode;
  /**
   * A reserved tag slot (the picker's "Day"/"Night" tags); always rendered,
   * empty when unused, so it never moves the card's text. An array renders
   * one tag part per entry, so with `tagInName` each tag joins the name as
   * its own word.
   */
  tag?: ReactNode;
  /** Set by the caller while this option's change is still preparing; the card shows a spinner after 300ms (design-system 6.19). */
  busy?: boolean;
  disabled?: boolean;
}

export interface HubChoiceCardsProps {
  /** The visible group label; not rendered when `labelledBy` names the group. */
  legend: string;
  /** The id of an element outside that names the group; the visible legend is then not rendered. */
  labelledBy?: string;
  /** Each card's accessible name is its label followed by its tags (the picker's "Open Sky, Day, Night"). */
  tagInName?: boolean;
  /**
   * The already-checked card was activated again (click, Space or Enter),
   * which a radio never reports as a change: the picker's "reset this look".
   */
  onActivate?(value: string): void;
  /** Select at once instead of sliding the frame, for a control whose stepped travel reads badly. */
  instantSelection?: boolean;
  options: readonly HubChoiceCardOption[];
  value: string | null;
  onValueChange(value: string): void;
  /** Synchronous draft intent for Save; heavy onValueChange stays debounced. */
  onValueIntent?(value:string):void;
  /** Heavy previews (art, a portal) apply after this debounce, so arrowing across cards never restyles every one of them (design-system 6.19). Default 150ms. */
  debounceMs?: number;
  message?: ReactNode;
  disabled?: boolean;
  className?: string;
  /**
   * "preview" (the default): a card over a 16:9 preview (the experience picker, backdrops).
   * "compact" (THEME2): a small icon tile beside the label and description, for choices whose
   * preview is only a glyph (channel type, channel access, join policy).
   */
  variant?: "preview" | "compact";
}

// design-system 6.19: after 300ms a still-preparing card shows its spinner.
const CARD_BUSY_APPEAR_DELAY_MS = 300;
const DEFAULT_DEBOUNCE_MS = 150;

/**
 * A radio group of preview cards (design-system 6.19), used for "Pick your
 * experience" and similar heavy-preview choices. Built on native radios (APG
 * behavior for Tab and the arrow keys for free); Home and End are added on
 * top, guarded so Alt/Ctrl/Meta combinations -- the app's own shortcuts --
 * are left alone. The selection frame is inside the checked card and slides
 * in from the previous one (`SlidingIndicator`), so nothing shifts.
 */
export function HubChoiceCards({
  legend,
  labelledBy,
  tagInName = false,
  onActivate,
  instantSelection = false,
  options,
  value,
  onValueChange,
  onValueIntent,
  debounceMs = DEFAULT_DEBOUNCE_MS,
  message,
  disabled = false,
  className,
  variant = "preview",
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
    onValueIntent?.(next);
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
      className={anatomyClass("choice-cards", "root", ["hub-choice-cards", className].filter(Boolean).join(" "))}
      data-scope="choice-cards"
      data-part="root"
      data-variant={variant === "compact" ? "compact" : undefined}
      aria-labelledby={labelledBy}
      onKeyDown={handleKeyDown}
    >
      {labelledBy === undefined && (
        <legend data-scope="choice-cards" data-part="label" data-type="row-title" className="hub-has-scope hub-scope-choice-cards hub-has-part hub-part-label">
          {legend}
        </legend>
      )}
      <div data-scope="choice-cards" data-part="items" className="hub-has-scope hub-scope-choice-cards hub-has-part hub-part-items">
        {choiceSections(options).map((section,index)=>section.label===null?section.options.map((option)=><ChoiceCard
            key={option.value}
            option={option}
            name={name}
            frameId={frameId}
            checked={displayValue === option.value}
            disabled={disabled}
            messageId={message !== undefined ? messageId : undefined}
            tagInName={tagInName}
            onChecked={() => commit(option.value)}
            onActivate={onActivate === undefined ? undefined : () => onActivate(option.value)}
            instantSelection={instantSelection}
          />): (
          <div key={`${section.label}:${index}`} role="group" aria-labelledby={`${name}-section-${index}`} data-scope="choice-cards" data-part="group" className="hub-has-scope hub-scope-choice-cards hub-has-part hub-part-group">
            <div id={`${name}-section-${index}`} data-scope="choice-cards" data-part="group-label" className="hub-has-scope hub-scope-choice-cards hub-has-part hub-part-group-label">{section.label}</div>
            {section.options.map((option)=><ChoiceCard
            key={option.value}
            option={option}
            name={name}
            frameId={frameId}
            checked={displayValue === option.value}
            disabled={disabled}
            messageId={message !== undefined ? messageId : undefined}
            tagInName={tagInName}
            onChecked={() => commit(option.value)}
            onActivate={onActivate === undefined ? undefined : () => onActivate(option.value)}
            instantSelection={instantSelection}
          />)}
          </div>
        ))}
      </div>
      {message !== undefined && (
        <div id={messageId} data-scope="choice-cards" data-part="message" data-type="caption" className="hub-has-scope hub-scope-choice-cards hub-has-part hub-part-message">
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
  tagInName,
  instantSelection,
  onChecked,
  onActivate,
}: {
  option: HubChoiceCardOption;
  name: string;
  frameId: string;
  checked: boolean;
  disabled: boolean;
  /** The group message's id, part of every card's description. */
  messageId: string | undefined;
  tagInName: boolean;
  instantSelection: boolean;
  onChecked(): void;
  /** Set when the group reports re-activation of the checked card. */
  onActivate: (() => void) | undefined;
}) {
  const itemDisabled = disabled || option.disabled === true;
  const showBusy = useDelayedCardBusy(option.busy === true);
  const labelId = useId();
  const tagId = useId();
  const descriptionId = useId();
  const tags = tagList(option.tag);
  const nameIds = [labelId, ...(tagInName ? tags.map((_, index) => `${tagId}-${index}`) : [])].join(" ");

  return (
    <label
      data-scope="choice-cards"
      data-part="item"
      data-state={checked ? "checked" : "unchecked"}
      data-disabled={itemDisabled ? "" : undefined}
      data-busy={showBusy ? "" : undefined} className="hub-has-scope hub-scope-choice-cards hub-has-part hub-part-item"
    >
      <input
        type="radio"
        name={name}
        value={option.value}
        checked={checked}
        disabled={itemDisabled}
        // The accessible name is the label (and, with tagInName, each tag as
        // its own word); the description is the accessible *description*,
        // never concatenated into the name.
        aria-labelledby={nameIds}
        aria-describedby={
          [option.description !== undefined ? descriptionId : undefined, messageId]
            .filter((id): id is string => id !== undefined)
            .join(" ") || undefined
        }
        data-scope="choice-cards"
        data-part="item-input"
        onChange={onChecked}
        // A click, Space or Enter on the checked card changes nothing, so it
        // is reported as a re-activation.
        onClick={() => {
          if (isChoiceCardReactivation(checked, "click")) onActivate?.();
        }}
        onKeyDown={(event) => {
          if (onActivate === undefined || !isChoiceCardReactivation(checked, event.key)) return;
          event.preventDefault();
          onActivate();
        }} className="hub-has-scope hub-scope-choice-cards hub-has-part hub-part-item-input"
      />
      {option.preview !== undefined && (
        <span data-scope="choice-cards" data-part="item-preview" aria-hidden="true" className="hub-has-scope hub-scope-choice-cards hub-has-part hub-part-item-preview">
          {option.preview}
        </span>
      )}
      <span data-scope="choice-cards" data-part="item-tag" className="hub-has-scope hub-scope-choice-cards hub-has-part hub-part-item-tag">
        {tags.map((tag, index) => (
          <span key={index} id={`${tagId}-${index}`} data-scope="choice-cards" data-part="item-tag-text" className="hub-has-scope hub-scope-choice-cards hub-has-part hub-part-item-tag-text">
            {tag}
          </span>
        ))}
      </span>
      <span id={labelId} data-scope="choice-cards" data-part="item-label" data-type="body" className="hub-has-scope hub-scope-choice-cards hub-has-part hub-part-item-label">
        {option.label}
      </span>
      {option.description !== undefined && (
        <span id={descriptionId} data-scope="choice-cards" data-part="item-description" data-type="caption" className="hub-has-scope hub-scope-choice-cards hub-has-part hub-part-item-description">
          {option.description}
        </span>
      )}
      <span data-scope="choice-cards" data-part="item-indicator" aria-hidden="true" className="hub-has-scope hub-scope-choice-cards hub-has-part hub-part-item-indicator">
        {showBusy && <HubSpinner size={12} />}
      </span>
      {checked && (
        <SlidingIndicator
          group={`choice-cards:${frameId}:selection`}
          instant={instantSelection}
          data-scope="choice-cards"
          data-part="selection"
          aria-hidden="true" className="hub-has-scope hub-scope-choice-cards hub-has-part hub-part-selection"
        />
      )}
    </label>
  );
}

/**
 * Whether an event on a card's radio re-activates it: a click, Space or
 * Enter on the card that is already checked, which a radio never reports as
 * a change (Chromium fires no click for Space on a checked radio, so Space
 * is read from the keydown itself).
 */
export function isChoiceCardReactivation(checked: boolean, trigger: string): boolean {
  return checked && (trigger === "click" || trigger === " " || trigger === "Enter");
}

/** A card's tags: an array renders one tag part per entry; a single node is one tag; nothing is none. */
function tagList(tag: ReactNode): ReactNode[] {
  if (tag === undefined || tag === null || tag === false || tag === "") return [];
  return Array.isArray(tag) ? tag.filter((entry) => entry !== undefined && entry !== null && entry !== false) : [tag];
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

/** Contiguous groups preserve caller order and one keyboard/radio sequence. */
export function choiceSections(options:readonly HubChoiceCardOption[]):Array<{label:string|null;options:HubChoiceCardOption[]}> {
  const sections:Array<{label:string|null;options:HubChoiceCardOption[]}>=[];
  for(const option of options){const label=option.group??null;const last=sections.at(-1);if(last?.label===label)last.options.push(option);else sections.push({label,options:[option]});}
  return sections;
}
