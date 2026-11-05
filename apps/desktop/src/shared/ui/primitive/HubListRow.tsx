import { anatomyProps } from "../anatomy";
import { forwardRef, type ForwardedRef, type HTMLAttributes, type ReactNode } from "react";

import { SlidingIndicator } from "./HubSegmented";

export interface HubListRowProps extends HTMLAttributes<HTMLElement> {
  as?: "div" | "li";
  icon?: ReactNode;
  label: ReactNode;
  meta?: ReactNode;
  end?: ReactNode;
  selected?: boolean;
  /** Sets `aria-current="page"` (the open channel or route). */
  current?: boolean;
  /**
   * Shares one sliding selection highlight across every row in this list
   * (`SlidingIndicator`, design-system 6.36) -- pass the *same*
   * id to every row of one list, one that is under `LIST_ANIMATE_MAX`
   * (150) rows or windowed lists switch it instantly instead.
   */
  layoutId?: string;
}

/** Grid `icon | label | meta | end` (design-system 6.36). */
export const HubListRow = forwardRef<HTMLElement, HubListRowProps>(function HubListRow(
  { as: Element = "div", icon, label, meta, end, selected, current, layoutId, className, ...props },
  ref,
) {
  return (
    <Element
      ref={ref as ForwardedRef<HTMLDivElement & HTMLLIElement>}
      {...anatomyProps("div", {
"className": ["hub-list-row", className].filter(Boolean).join(" "),
"data-scope": "list-row",
"data-part": "root",
"data-selected": selected === true ? "" : undefined,
"aria-current": current === true ? "page" : undefined,
...(props)
})}
    >
      {icon !== undefined && (
        <span data-scope="list-row" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-list-row hub-has-part hub-part-icon">
          {icon}
        </span>
      )}
      <span data-scope="list-row" data-part="label" data-type="nav-item" className="hub-has-scope hub-scope-list-row hub-has-part hub-part-label">
        {label}
      </span>
      {meta !== undefined && (
        <span data-scope="list-row" data-part="meta" data-type="caption" className="hub-has-scope hub-scope-list-row hub-has-part hub-part-meta">
          {meta}
        </span>
      )}
      {end !== undefined && (
        <span data-scope="list-row" data-part="end" className="hub-has-scope hub-scope-list-row hub-has-part hub-part-end">
          {end}
        </span>
      )}
      {selected === true && layoutId !== undefined && (
        <SlidingIndicator group={layoutId} data-scope="list-row" data-part="selection" aria-hidden="true" className="hub-has-scope hub-scope-list-row hub-has-part hub-part-selection" />
      )}
    </Element>
  );
});
