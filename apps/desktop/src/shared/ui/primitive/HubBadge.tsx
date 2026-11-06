import { anatomyClass } from "../anatomy";
import type { ReactNode } from "react";
import { DESCENDER } from "./HubKbd";

export type HubBadgeKind = "count" | "attention" | "dot" | "label";
export type HubBadgeTone = "neutral" | "accent" | "positive" | "warning" | "danger" | "info";
export type HubBadgeEmphasis = "solid" | "soft" | "outline";
export type HubBadgeSize = "xs" | "sm" | "md";

export interface HubBadgeProps {
  kind: HubBadgeKind;
  tone?: HubBadgeTone;
  emphasis?: HubBadgeEmphasis;
  size?: HubBadgeSize;
  /** The count for "count"/"attention" (a number) or the pill's text for "label"; "dot" ignores it. */
  value?: number | string;
  /** Formats a numeric `value` (locale and the "100+"-style cap are the caller's, design-system 6.28). */
  format?: (value: number) => string;
  icon?: ReactNode;
  className?: string;
}

/**
 * The unread/attention pill, a status or role label, or a bare dot
 * (design-system 6.28). Always `aria-hidden`: the owning row or button
 * carries the real accessible name ("general, 3 unread"), never the badge
 * itself. Tabular figures come from `data-numeric` on the label part.
 */
export function HubBadge({
  kind,
  tone = "neutral",
  emphasis = "soft",
  size = "sm",
  value,
  format,
  icon,
  className,
}: HubBadgeProps) {
  const display =
    kind === "dot"
      ? null
      : typeof value === "number"
        ? (format?.(value) ?? String(value))
        : (value ?? null);
  return (
    <span
      className={anatomyClass("badge", "root", ["hub-badge", className].filter(Boolean).join(" "))}
      aria-hidden="true"
      data-scope="badge"
      data-part="root"
      data-kind={kind}
      data-tone={tone}
      data-emphasis={emphasis}
      data-size={size}
    >
      {icon !== undefined && (
        <span data-scope="badge" data-part="icon" className="hub-has-scope hub-scope-badge hub-has-part hub-part-icon">
          {icon}
        </span>
      )}
      {display !== null && (
        <span data-scope="badge" data-part="label" data-type="badge" data-numeric=""
          data-trim={DESCENDER.test(display) ? undefined : ""}
          className="hub-has-scope hub-scope-badge hub-has-part hub-part-label">
          {display}
        </span>
      )}
    </span>
  );
}
