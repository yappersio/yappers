import type { ReactNode } from "react";

import {
  UtilityFrame,
  type UtilityFrameEdge,
  type UtilityFrameSize,
} from "./UtilityFrame";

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
      role="complementary"
      aria-labelledby={labelledBy}
      header={header}
      footer={footer}
    >
      {children}
    </UtilityFrame>
  );
}
