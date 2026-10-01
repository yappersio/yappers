import type { HTMLAttributes, ReactNode } from "react";

export type HubCalloutTone = "neutral" | "accent" | "positive" | "warning" | "danger" | "info";

export interface HubCalloutProps extends HTMLAttributes<HTMLElement> {
  tone?: HubCalloutTone;
  icon?: ReactNode;
  title: string;
  /** A dismiss control beside the title, independent of the detail's height. */
  headerAction?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
}

/**
 * design-system 6.38 (was `HubRibbon`, design-system Appendix C -- see
 * `guards/deprecations.ts`). Lives in a reserved region (the context column,
 * a region's notice slot, a dialog's feedback slot), never inserted above
 * content being read (design-system 8.1).
 */
export function HubCallout({ tone = "info", icon, title, headerAction, actions, children, className, ...props }: HubCalloutProps) {
  return (
    <section
      className={["hub-callout", className].filter(Boolean).join(" ")}
      data-scope="callout"
      data-part="root"
      data-tone={tone}
      data-header-action={headerAction === undefined ? undefined : ""}
      {...props}
    >
      {icon !== undefined && (
        <span data-scope="callout" data-part="icon" aria-hidden="true">
          {icon}
        </span>
      )}
      <strong data-scope="callout" data-part="title" data-type="body">
        {title}
      </strong>
      {headerAction !== undefined && (
        <div data-scope="callout" data-part="header-action">
          {headerAction}
        </div>
      )}
      <div data-scope="callout" data-part="body" data-type="body">
        {children}
      </div>
      {actions !== undefined && (
        <div data-scope="callout" data-part="actions">
          {actions}
        </div>
      )}
    </section>
  );
}
