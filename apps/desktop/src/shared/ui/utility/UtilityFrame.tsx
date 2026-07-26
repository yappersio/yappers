import type { HTMLAttributes, ReactNode } from "react";

import { GlassSurface } from "../material/Surfaces";

export type UtilityFramePresentation = "rail" | "sheet";
export type UtilityFrameEdge = "left" | "right";
export type UtilityFrameSize = "compact" | "standard" | "wide";

interface UtilityFrameProps
  extends Omit<HTMLAttributes<HTMLElement>, "children"> {
  kind: string;
  presentation: UtilityFramePresentation;
  compactPresentation?: "sheet";
  edge: UtilityFrameEdge;
  size: UtilityFrameSize;
  header?: ReactNode;
  children: ReactNode;
  footer?: ReactNode;
}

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
  return (
    <GlassSurface
      as="aside"
      material="floating"
      className={joinClassNames("utility-frame", className)}
      data-utility-frame-kind={kind}
      data-utility-presentation={presentation}
      data-utility-compact-presentation={compactPresentation}
      data-utility-edge={edge}
      data-utility-size={size}
      {...props}
    >
      {header === undefined ? null : (
        <div className="utility-frame-header" data-utility-slot="header">
          {header}
        </div>
      )}
      <div className="utility-frame-body" data-utility-slot="body">
        {children}
      </div>
      {footer === undefined ? null : (
        <div className="utility-frame-footer" data-utility-slot="footer">
          {footer}
        </div>
      )}
    </GlassSurface>
  );
}

function joinClassNames(...values: (string | undefined)[]) {
  return values.filter(Boolean).join(" ");
}
