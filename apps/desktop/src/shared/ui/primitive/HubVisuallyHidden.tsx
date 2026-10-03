import { anatomyProps } from "../anatomy";
import type { ElementType, HTMLAttributes, ReactNode } from "react";

/**
 * Accessible-only text (design-system 6.45): visually hidden, still read by
 * assistive technology and still reachable by Ctrl+F-style in-page search.
 * `as` picks the host element (`span` by default; `div` for a live region).
 */
export function HubVisuallyHidden({
  as: Element = "span",
  className,
  children,
  ...props
}: HTMLAttributes<HTMLElement> & { as?: ElementType; children: ReactNode }) {
  return (
    <Element
      {...anatomyProps("div", {
"className": ["hub-visually-hidden", className].filter(Boolean).join(" "),
"data-scope": "visually-hidden",
"data-part": "root",
...(props)
})}
    >
      {children}
    </Element>
  );
}
