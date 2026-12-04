import { anatomyClass } from "../anatomy";
import { useEffect, useId, useRef, useState } from "react";
import { Check, Copy } from "lucide-react";

import { HubIconButton } from "./HubButton";
import { HubTooltip } from "./HubTooltip";
import { HubVisuallyHidden } from "./HubVisuallyHidden";
import { announceMessage } from "./liveAnnouncer";

export interface HubCopyFieldProps {
  value: string;
  /** The value's own label (e.g. "Invite link"); it joins the copy button's accessible name. */
  label: string;
  copyLabel: string;
  copiedLabel: string;
  /** Shown in the reserved message line (and announced) when the clipboard write fails (design-system 6.41). */
  failedLabel?: string;
  className?: string;
  /** A short code typed or read aloud: shown whole on one wrapping run, never cut with an ellipsis. */
  noCut?: boolean;
}

const COPIED_HOLD_MS = 1200;
/** The characters a cut value always keeps at its end: the last group of a code, id or link. */
const TAIL_LENGTH = 6;

/**
 * design-system 6.41: a read-only value (an invite link, a code, an id) in a text field's frame,
 * on one line, with its copy button inline at the field's end. A value too long for its field is
 * cut in the middle: its start and its last characters stay ("https://yapp.contact/#6ODP…MXAM4"),
 * never a break after "https:" or inside a code. The value stays selectable, the truncation
 * tooltip shows it whole, and assistive technology reads it whole. The copy button morphs Copy to
 * Check for 1.2 s after a successful `navigator.clipboard.writeText` (an action, not a toggle: no
 * `aria-pressed`); its accessible name joins the current action ("Copy" or "Copied") with the
 * value's label, and "Copied" is announced. A failed write shows `failedLabel` in the message line.
 */
export function HubCopyField({
  value,
  label,
  copyLabel,
  copiedLabel,
  failedLabel,
  className,
  noCut = false,
}: HubCopyFieldProps) {
  const [status, setStatus] = useState<"idle" | "copied" | "failed">("idle");
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const actionId = useId();
  const labelId = useId();

  useEffect(
    () => () => {
      if (timer.current !== null) clearTimeout(timer.current);
    },
    [],
  );

  const handleCopy = () => {
    void navigator.clipboard.writeText(value).then(
      () => {
        setStatus("copied");
        announceMessage(copiedLabel);
        if (timer.current !== null) clearTimeout(timer.current);
        timer.current = setTimeout(() => setStatus("idle"), COPIED_HOLD_MS);
      },
      () => {
        setStatus("failed");
        if (failedLabel !== undefined) announceMessage(failedLabel);
      },
    );
  };

  const copied = status === "copied";
  const [head, tail] = splitTail(value);
  return (
    <span
      className={anatomyClass("copy-field", "root", className)}
      data-scope="copy-field"
      data-part="root"
      data-state={status}
      data-nocut={noCut ? "" : undefined}
    >
      {/* The read-only text field's own frame (6.11), so every look draws it as it draws a field. */}
      <HubTooltip kind="truncation" content={value} disabled={noCut}>
      <span data-scope="text-field" data-part="control" data-size="md" data-readonly=""
        className="hub-has-scope hub-scope-text-field hub-has-part hub-part-control">
          <span data-scope="copy-field" data-part="value" data-type="code" translate="no" aria-hidden="true"
            className="hub-has-scope hub-scope-copy-field hub-has-part hub-part-value">
            <span data-scope="copy-field" data-part="head" data-truncate={noCut ? undefined : ""}
              className="hub-has-scope hub-scope-copy-field hub-has-part hub-part-head">{head}</span>
            {tail !== "" && (
              <span data-scope="copy-field" data-part="tail"
                className="hub-has-scope hub-scope-copy-field hub-has-part hub-part-tail">{tail}</span>
            )}
          </span>
        <HubVisuallyHidden>{value}</HubVisuallyHidden>
        <span id={actionId} hidden>
          {copied ? copiedLabel : copyLabel}
        </span>
        <span id={labelId} hidden>
          {label}
        </span>
        <HubIconButton
          size="sm"
          label={copied ? copiedLabel : copyLabel}
          aria-labelledby={`${actionId} ${labelId}`}
          onClick={handleCopy}
          icon={<Copy aria-hidden="true" size={16} />}
          iconAlt={<Check aria-hidden="true" size={16} />}
          data-state={copied ? "done" : "idle"}
        />
      </span>
      </HubTooltip>
      {failedLabel !== undefined && (
        <span data-scope="copy-field" data-part="message" data-type="caption" className="hub-has-scope hub-scope-copy-field hub-has-part hub-part-message">
          {status === "failed" ? failedLabel : null}
        </span>
      )}
    </span>
  );
}

/** The value as its cuttable start and the end it always keeps; a short value is all start. */
export function splitTail(value: string): [string, string] {
  if (value.length <= TAIL_LENGTH * 2) return [value, ""];
  return [value.slice(0, -TAIL_LENGTH), value.slice(-TAIL_LENGTH)];
}
