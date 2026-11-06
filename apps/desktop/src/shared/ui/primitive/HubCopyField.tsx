import { anatomyClass } from "../anatomy";
import { useEffect, useId, useRef, useState } from "react";
import { Check, Copy } from "lucide-react";

import { HubIconButton } from "./HubButton";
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
  /**
   * "middle" truncates ids visually ("7f3a...9c21"); "code" shows a whole `PREFIX:BODY` code and,
   * where it does not fit on one line, breaks it after the colon. The full value stays selectable
   * and is what assistive technology reads.
   */
  format?: "full" | "middle" | "code";
  className?: string;
}

const COPIED_HOLD_MS = 1200;

/**
 * design-system 6.41: the copy button morphs Copy to Check for 1.2s after a
 * successful `navigator.clipboard.writeText` (an action, not a toggle: no
 * `aria-pressed`); its accessible name joins the current action ("Copy" or
 * "Copied") with the value's label, and "Copied" is announced. The value
 * stays selectable text (Fira Code), middle-truncated for ids only when
 * `format="middle"`; assistive technology reads the full value. A failed
 * write shows `failedLabel` in the message line.
 */
export function HubCopyField({
  value,
  label,
  copyLabel,
  copiedLabel,
  failedLabel,
  format = "full",
  className,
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
  return (
    <span
      className={anatomyClass("copy-field", "root", ["hub-copy-field", className].filter(Boolean).join(" "))}
      data-scope="copy-field"
      data-part="root"
      data-state={status}
    >
      <span data-scope="copy-field" data-part="value" data-type="body" aria-hidden="true"
        data-format={format === "code" ? "code" : undefined}
        className="hub-has-scope hub-scope-copy-field hub-has-part hub-part-value">
        {format === "middle" ? middleTruncate(value) : format === "code" ? codeParts(value) : value}
      </span>
      <HubVisuallyHidden>{value}</HubVisuallyHidden>
      <span id={actionId} hidden>
        {copied ? copiedLabel : copyLabel}
      </span>
      <span id={labelId} hidden>
        {label}
      </span>
      <HubIconButton
        label={copied ? copiedLabel : copyLabel}
        aria-labelledby={`${actionId} ${labelId}`}
        onClick={handleCopy}
        icon={<Copy aria-hidden="true" size={16} />}
        iconAlt={<Check aria-hidden="true" size={16} />}
        data-state={copied ? "done" : "idle"}
      />
      {failedLabel !== undefined && (
        <span data-scope="copy-field" data-part="message" data-type="caption" className="hub-has-scope hub-scope-copy-field hub-has-part hub-part-message">
          {status === "failed" ? failedLabel : null}
        </span>
      )}
    </span>
  );
}

/** A code's prefix and body, with a line break opportunity after the colon (no character copied). */
function codeParts(value: string) {
  const colon = value.indexOf(":");
  if (colon < 0) return value;
  return (
    <>
      {value.slice(0, colon + 1)}
      <wbr />
      {value.slice(colon + 1)}
    </>
  );
}

function middleTruncate(value: string): string {
  if (value.length <= 13) return value;
  return `${value.slice(0, 7)}\u2026${value.slice(-4)}`;
}
