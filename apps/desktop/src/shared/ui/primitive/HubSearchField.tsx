import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { Search } from "lucide-react";

import { isImeKey } from "../composite/sendMorphModel";
import { HubIconButton, type HubButtonShortcut } from "./HubButton";
import { HubKbd } from "./HubKbd";
import { HubSpinner } from "./HubSpinner";
import { HubTextFieldChrome } from "./HubTextField";
import { HubVisuallyHidden } from "./HubVisuallyHidden";

const SPINNER_DELAY_MS = 150;
const LIVE_DEBOUNCE_MS = 200;

export interface HubSearchFieldProps {
  value: string;
  onValueChange(value: string): void;
  /** Backend searches (`submitMode: "enter"`) call this on Enter; live ones call it debounced, as the value settles. */
  onSubmit?(value: string): void;
  busy?: boolean;
  /** Shown as a trailing `HubKbd` while the field is empty and unfocused ("Ctrl+F"). */
  shortcut?: HubButtonShortcut;
  clearLabel: string;
  placeholder?: string;
  /** The accessible name, when this field is not wrapped in a `HubField`. */
  label?: string;
  /** The polite live-region text for a result count ("5 results"), announced as it changes. */
  resultCountLabel?: string;
  /** "live" (default) debounces `onSubmit` 200ms as the value settles; "enter" submits only on Enter (design-system 6.15). */
  submitMode?: "live" | "enter";
  disabled?: boolean;
  className?: string;
  /** `HubField`'s wiring, forwarded to the search input. */
  id?: string;
  "aria-labelledby"?: string;
  "aria-describedby"?: string;
  "aria-invalid"?: boolean;
  "aria-required"?: boolean;
}

/**
 * A search field that owns its own submit (design-system 6.15): `root` gets
 * `role="search"`. Escape clears, then blurs on a second Escape; Enter
 * submits (or opens the first result, the owner's job once Down has moved
 * into results, turning this into a combobox).
 */
export function HubSearchField({
  value,
  onValueChange,
  onSubmit,
  busy = false,
  shortcut,
  clearLabel,
  placeholder,
  label,
  resultCountLabel,
  submitMode = "live",
  disabled = false,
  className,
  id,
  "aria-labelledby": labelledBy,
  "aria-describedby": describedBy,
  "aria-invalid": invalid,
  "aria-required": required,
}: HubSearchFieldProps) {
  const [focused, setFocused] = useState(false);
  const [showSpinner, setShowSpinner] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!busy) {
      setShowSpinner(false);
      return;
    }
    const timer = setTimeout(() => setShowSpinner(true), SPINNER_DELAY_MS);
    return () => clearTimeout(timer);
  }, [busy]);

  useEffect(() => {
    if (submitMode !== "live" || onSubmit === undefined) return;
    const timer = setTimeout(() => onSubmit(value), LIVE_DEBOUNCE_MS);
    return () => clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- debounced on `value` only; a changing `onSubmit` identity should not restart the timer.
  }, [value, submitMode]);

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (isImeKey(event.nativeEvent)) return;
    if (event.key === "Escape") {
      if (value.length > 0) {
        event.preventDefault();
        onValueChange("");
      } else {
        inputRef.current?.blur();
      }
      return;
    }
    if (event.key === "Enter" && submitMode === "enter") {
      onSubmit?.(value);
    }
  };

  const showShortcut = value.length === 0 && !focused;
  const showClear = value.length > 0;

  return (
    <span data-scope="search-field" data-part="root" role={onSubmit !== undefined ? "search" : undefined} className="hub-has-scope hub-scope-search-field hub-has-part hub-part-root">
      <HubTextFieldChrome
        ref={inputRef}
        scope="search-field"
        type="search"
        className={className}
        size="md"
        disabled={disabled}
        busy={false}
        value={value}
        placeholder={placeholder}
        id={id}
        aria-label={labelledBy === undefined ? label : undefined}
        aria-labelledby={labelledBy}
        aria-describedby={describedBy}
        aria-invalid={invalid}
        aria-required={required}
        aria-keyshortcuts={shortcut === undefined ? undefined : (shortcut.ariaKeyShortcuts ?? shortcut.keys.join("+"))}
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
        onChange={(event) => onValueChange(event.target.value)}
        onKeyDown={handleKeyDown}
        leading={
          <span data-scope="search-field" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-search-field hub-has-part hub-part-icon">
            {showSpinner ? <HubSpinner size={12} /> : <Search size={16} />}
          </span>
        }
        trailing={
          <span data-scope="search-field" data-part="end" className="hub-has-scope hub-scope-search-field hub-has-part hub-part-end">
            {showClear ? (
              <HubIconButton label={clearLabel} size="sm" tabIndex={-1} onClick={() => onValueChange("")} icon={<ClearGlyph />} />
            ) : (
              // The visual Kbd is aria-hidden; the input carries aria-keyshortcuts (6.29).
              showShortcut &&
              shortcut !== undefined && (
                <span aria-hidden="true">
                  <HubKbd keys={shortcut.keys} />
                </span>
              )
            )}
          </span>
        }
      />
      {resultCountLabel !== undefined && (
        <HubVisuallyHidden as="span" role="status" aria-live="polite" data-scope="search-field" data-part="result-count" className="hub-has-scope hub-scope-search-field hub-has-part hub-part-result-count">
          {resultCountLabel}
        </HubVisuallyHidden>
      )}
    </span>
  );
}

function ClearGlyph() {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M4 4l8 8M12 4l-8 8" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
    </svg>
  );
}
