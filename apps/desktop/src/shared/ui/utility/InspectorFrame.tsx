import type { ReactNode } from "react";

import { UtilityFrame, type UtilityFrameEdge, type UtilityFrameSize } from "./UtilityFrame";

interface InspectorFrameProps {
  id?: string;
  kind: string;
  labelledBy: string;
  edge?: UtilityFrameEdge;
  size?: UtilityFrameSize;
  className?: string;
  header: ReactNode;
  children: ReactNode;
  footer?: ReactNode;
}

/**
 * An inspector's frame: a `HubSheet` through `UtilityFrame`, docked in the
 * context column or an overlay sheet by the host's presentation. Deprecated:
 * new code uses `HubSheet`; P1C-z deletes this once no feature imports it.
 */
export function InspectorFrame({
  id,
  kind,
  labelledBy,
  edge = "right",
  size = "standard",
  className,
  header,
  children,
  footer,
}: InspectorFrameProps) {
  return (
    <UtilityFrame
      id={id}
      kind={kind}
      presentation="rail"
      compactPresentation="sheet"
      edge={edge}
      size={size}
      className={className}
      aria-labelledby={labelledBy}
      header={header}
      footer={footer}
    >
      {children}
    </UtilityFrame>
  );
}
