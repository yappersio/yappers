import { anatomyProps } from "../anatomy";
import type { HTMLAttributes, ReactNode } from "react";

export type HubStatusVariant = "info" | "pending" | "success" | "warning" | "danger" | "offline";
export type HubStatusTone = "info" | "positive" | "warning" | "danger" | "neutral";

export interface HubStatusProps extends HTMLAttributes<HTMLSpanElement> {
  variant: HubStatusVariant;
  icon?: ReactNode;
  /** An optional trailing action (Retry, Reconnect). */
  action?: ReactNode;
  /**
   * Every label this status can show (its state set, such as "Connected",
   * "Reconnecting...", "Offline"). The label box reserves the widest of
   * them, so a state change never resizes the pill or moves its neighbours
   * (design-system 6.39, 8.1).
   */
  labels?: readonly string[];
  children: ReactNode;
}

/**
 * The status pill (design-system 6.39): renders only real, backend-reported
 * states. The label is a stack: the active label (`children`) over hidden,
 * `aria-hidden` copies of every label in `labels`, so the box is as wide as
 * the widest of the set; a state change crossfades inside that fixed box.
 */
export function HubStatus({ variant, icon, action, labels, children, className, ...props }: HubStatusProps) {
  return (
    <span
      {...anatomyProps("span", {
"className": ["hub-status", `hub-status-${variant}`, className].filter(Boolean).join(" "),
"data-scope": "status",
"data-part": "root",
"data-tone": statusTone(variant),
...(props)
})}
    >
      {icon !== undefined && (
        <span data-scope="status" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-status hub-has-part hub-part-icon">
          {icon}
        </span>
      )}
      <span data-scope="status" data-part="label" data-type="body" className="hub-has-scope hub-scope-status hub-has-part hub-part-label">
        <span key={typeof children === "string" ? children : undefined} data-scope="status" data-part="label-active" className="hub-has-scope hub-scope-status hub-has-part hub-part-label-active">
          {children}
        </span>
        {labels?.map((text) => (
          <span key={text} data-scope="status" data-part="label-reserve" aria-hidden="true" className="hub-has-scope hub-scope-status hub-has-part hub-part-label-reserve">
            {text}
          </span>
        ))}
      </span>
      {action !== undefined && (
        <span data-scope="status" data-part="action" className="hub-has-scope hub-scope-status hub-has-part hub-part-action">
          {action}
        </span>
      )}
    </span>
  );
}

function statusTone(variant: HubStatusVariant): HubStatusTone {
  switch (variant) {
    case "pending":
    case "warning":
      return "warning";
    case "success":
      return "positive";
    case "danger":
    case "offline":
      return "danger";
    default:
      return "info";
  }
}
