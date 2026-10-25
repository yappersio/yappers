import { ArrowDown, ArrowLeft, ArrowLeftRight, ArrowRight, ArrowUp } from "lucide-react";
import type { CSSProperties } from "react";
import type { WorkspaceRect } from "../model/types";

export interface WorkspaceDropGuideProps {
  /** Final landing rectangle, in stage-local coordinates. */
  rect: WorkspaceRect;
  /** The stable active hit region, in the same coordinate space. */
  zone: WorkspaceRect;
  label: string;
  kind: "window" | "outer";
  edge: "left" | "right" | "top" | "bottom" | "center";
}

const arrows = { left: ArrowLeft, right: ArrowRight, top: ArrowUp, bottom: ArrowDown, center: ArrowLeftRight };
const position = (rect: WorkspaceRect): CSSProperties => ({ left: rect.x, top: rect.y, width: rect.width, height: rect.height });

/** One active target guide; the actual windows still own all layout/morph feedback. */
export function WorkspaceDropGuide({ rect, zone, label, kind, edge }: WorkspaceDropGuideProps) {
  const Arrow = arrows[edge];
  const sameRegion = Math.abs(rect.x - zone.x) < .5 && Math.abs(rect.y - zone.y) < .5
    && Math.abs(rect.width - zone.width) < .5 && Math.abs(rect.height - zone.height) < .5;
  return <div className="workspace-drop-guide" data-drop-edge={edge} data-drop-kind={kind} aria-hidden="true">
    {(edge !== "center" || !sameRegion) && <div className="workspace-drop-guide-destination" style={position(rect)} />}
    <div className="workspace-drop-guide-zone" style={position(zone)} />
    <div className="workspace-drop-guide-anchor" style={position(zone)}>
      <span className="workspace-drop-guide-label"><Arrow aria-hidden="true" focusable="false" /><span>{label}</span></span>
    </div>
  </div>;
}
