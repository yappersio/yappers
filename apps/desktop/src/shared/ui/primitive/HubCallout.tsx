import { anatomyProps } from "../anatomy";
import type { HTMLAttributes, ReactNode } from "react";

export type HubCalloutTone = "neutral" | "accent" | "positive" | "warning" | "danger" | "info";

export interface HubCalloutProps extends Omit<HTMLAttributes<HTMLElement>, "title"> {
  tone?: HubCalloutTone;
  icon?: ReactNode;
  /** Omitted for a one-line note: the body alone, in the same frame. */
  title?: string;
  actions?: ReactNode;
  children?: ReactNode;
}

/**
 * design-system 6.38: the app's one notice. A quiet `info` note (nice to know, said once where it
 * matters), a `warning` the person should act on, a `danger` that cannot be undone, and the
 * outcome tones (`positive`, `neutral`, `accent`). It sits on its container's content edges in the
 * look's own frame (the card's radius or cut corner, a full border on a tinted fill); the title is
 * a row title and the body a caption, a fixed gap apart, as a settings row's label and description.
 * Lives in a reserved region (the context column, a region's notice slot, a card's rows, a
 * dialog's feedback slot), never inserted above content being read (design-system 8.1).
 */
export function HubCallout({ tone = "info", icon, title, actions, children, className, ...props }: HubCalloutProps) {
  return (
    <section
      {...anatomyProps("section", {
"className": ["hub-callout", className].filter(Boolean).join(" "),
"data-scope": "callout",
"data-part": "root",
"data-tone": tone,
...(icon !== undefined ? { "data-icon": "" } : {}),
...(props)
})}
    >
      {icon !== undefined && (
        <span data-scope="callout" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-callout hub-has-part hub-part-icon">
          {icon}
        </span>
      )}
      {title !== undefined && (
        <strong data-scope="callout" data-part="title" data-type="row-title" className="hub-has-scope hub-scope-callout hub-has-part hub-part-title">
          {title}
        </strong>
      )}
      {children !== undefined && children !== null && <div data-scope="callout" data-part="body" data-type="caption" className="hub-has-scope hub-scope-callout hub-has-part hub-part-body">
        {children}
      </div>}
      {actions !== undefined && (
        <div data-scope="callout" data-part="actions" className="hub-has-scope hub-scope-callout hub-has-part hub-part-actions">
          {actions}
        </div>
      )}
    </section>
  );
}
