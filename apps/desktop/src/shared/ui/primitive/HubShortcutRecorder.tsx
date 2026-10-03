import { anatomyClass } from "../anatomy";
import { useId, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";

import { useLayer } from "../overlay/layerStack";
import { HubButton } from "./HubButton";
import { HubKbd } from "./HubKbd";

export type HubShortcutRecorderStatus = "idle" | "registered" | "unavailable";

export interface HubShortcutRecorderProps {
  /** The current binding's display keys ("Ctrl", "Shift", "F13"), or `null` when unset. */
  value: readonly string[] | null;
  /**
   * A keydown while listening that is not a modifier alone (a lone Ctrl,
   * Shift, Alt or Win keeps listening, so Ctrl+K arrives as one K keydown
   * with `ctrlKey`). The caller derives and validates the binding (the
   * existing `scopedVoiceBindingFromEvent` for the push-to-talk key) and
   * returns `false` to keep listening (a reserved or incomplete
   * combination, whose rejection message the caller shows through `status`
   * and `statusLabel`); any other return ends listening.
   */
  onCapture(event: KeyboardEvent): boolean | void;
  onClear?(): void;
  /** Where the last global registration attempt landed (`globalShortcutStatus`, fed by the caller). */
  status?: HubShortcutRecorderStatus;
  recordLabel: string;
  listeningLabel: string;
  clearLabel: string;
  statusLabel?: string;
  disabled?: boolean;
  className?: string;
  /** `HubField`'s wiring, forwarded to the trigger button (its label joins the button's own text). */
  id?: string;
  "aria-labelledby"?: string;
  "aria-describedby"?: string;
  "aria-invalid"?: boolean;
}

/** Keys that only ever start a combination; listening continues past them. */
const MODIFIER_KEYS = new Set(["Control", "Shift", "Alt", "AltGraph", "Meta", "OS", "Hyper", "Super", "CapsLock"]);

/**
 * The push-to-talk key recorder (design-system 6.29, approved V9): a button
 * that enters listening mode with a live instruction and captures the next
 * combination from its own keydowns (never a window listener, so nothing
 * else in the app loses a keystroke). Backspace clears; Escape cancels
 * through a transient layer-stack entry, so it never also closes the
 * surrounding popover or dialog; leaving the button (blur or an outside
 * press) cancels too. The result renders as `HubKbd`. Listening shows a
 * stepped opacity pulse (CSS only).
 */
export function HubShortcutRecorder({
  value,
  onCapture,
  onClear,
  status,
  recordLabel,
  listeningLabel,
  clearLabel,
  statusLabel,
  disabled = false,
  className,
  id,
  "aria-labelledby": labelledBy,
  "aria-describedby": describedBy,
  "aria-invalid": invalid,
}: HubShortcutRecorderProps) {
  const [listening, setListening] = useState(false);
  const rootRef = useRef<HTMLSpanElement>(null);
  const contentId = useId();

  useLayer(listening, {
    kind: "popover",
    element: () => rootRef.current,
    onDismiss: () => setListening(false),
    onEscape: () => {
      setListening(false);
      return true;
    },
  });

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLButtonElement>) => {
    if (!listening || event.key === "Tab" || event.nativeEvent.isComposing) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Escape") {
      setListening(false);
      return;
    }
    if (MODIFIER_KEYS.has(event.key)) return;
    if (event.key === "Backspace") {
      setListening(false);
      onClear?.();
      return;
    }
    if (onCapture(event.nativeEvent) !== false) setListening(false);
  };

  return (
    <span
      ref={rootRef}
      className={anatomyClass("shortcut-recorder", "root", ["hub-shortcut-recorder", className].filter(Boolean).join(" "))}
      data-scope="shortcut-recorder"
      data-part="root"
      data-state={listening ? "listening" : "idle"}
    >
      <span data-scope="shortcut-recorder" data-part="trigger" aria-live="polite" className="hub-has-scope hub-scope-shortcut-recorder hub-has-part hub-part-trigger">
        <HubButton
          id={id}
          variant="secondary"
          disabled={disabled}
          aria-labelledby={labelledBy === undefined ? undefined : `${labelledBy} ${contentId}`}
          aria-describedby={describedBy}
          aria-invalid={invalid}
          onClick={() => setListening(true)}
          onKeyDown={handleKeyDown}
          onBlur={() => setListening(false)}
        >
          <span id={contentId}>{listening ? listeningLabel : value !== null ? <HubKbd keys={value} /> : recordLabel}</span>
        </HubButton>
      </span>
      {value !== null && !listening && onClear !== undefined && (
        <span data-scope="shortcut-recorder" data-part="clear" className="hub-has-scope hub-scope-shortcut-recorder hub-has-part hub-part-clear">
          <HubButton variant="ghost" size="sm" disabled={disabled} onClick={onClear}>
            {clearLabel}
          </HubButton>
        </span>
      )}
      {status !== undefined && statusLabel !== undefined && (
        <span data-scope="shortcut-recorder" data-part="status" data-tone={status === "unavailable" ? "warning" : "neutral"} data-type="caption" className="hub-has-scope hub-scope-shortcut-recorder hub-has-part hub-part-status">
          {statusLabel}
        </span>
      )}
    </span>
  );
}
