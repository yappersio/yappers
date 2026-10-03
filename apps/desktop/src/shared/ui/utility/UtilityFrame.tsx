import { anatomyProps } from "../anatomy";
import type { HTMLAttributes, ReactNode } from "react";

import { useSheetHost } from "../overlay/HubSheet";

export type UtilityFramePresentation = "rail" | "sheet";
export type UtilityFrameEdge = "left" | "right";
export type UtilityFrameSize = "compact" | "standard" | "wide";

interface UtilityFrameProps extends Omit<HTMLAttributes<HTMLElement>, "children"> {
  kind: string;
  presentation: UtilityFramePresentation;
  compactPresentation?: "sheet";
  edge: UtilityFrameEdge;
  size: UtilityFrameSize;
  header?: ReactNode;
  children: ReactNode;
  footer?: ReactNode;
}

/**
 * The older utility frame, now the body of a `HubSheet` (design-system 7.7):
 * the Utility Layer's `InspectorHost` draws the sheet (docked in the context
 * column, else an overlay) and this draws the frame inside it: its header,
 * body and footer parts, with the `data-utility-*` hooks. It never registers
 * a layer of its own. Deprecated: new code uses `HubSheet`; P1C-z deletes
 * this once no feature imports it.
 */
export function UtilityFrame({
  kind,
  presentation,
  compactPresentation,
  edge,
  size,
  header,
  children,
  footer,
  className,
  ...props
}: UtilityFrameProps) {
  const host = useSheetHost();
  return (
    <section
      role="complementary"
      {...anatomyProps("section", {
...(props),
"className": className,
"data-scope": "sheet",
"data-part": "frame",
"data-presentation": host?.presentation ?? "docked",
"data-utility-frame-kind": kind,
"data-utility-presentation": presentation,
"data-utility-compact-presentation": compactPresentation,
"data-utility-edge": edge,
"data-utility-size": size
})}
    >
      {header !== undefined && (
        <div data-scope="sheet" data-part="header" data-utility-slot="header" className="hub-has-scope hub-scope-sheet hub-has-part hub-part-header">
          {header}
        </div>
      )}
      <div data-scope="sheet" data-part="body" data-utility-slot="body" className="hub-has-scope hub-scope-sheet hub-has-part hub-part-body">
        {children}
      </div>
      {footer !== undefined && (
        <div data-scope="sheet" data-part="footer" data-utility-slot="footer" className="hub-has-scope hub-scope-sheet hub-has-part hub-part-footer">
          {footer}
        </div>
      )}
    </section>
  );
}
