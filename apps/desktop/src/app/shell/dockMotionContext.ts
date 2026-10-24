import { createContext, type CSSProperties } from "react";

/** The shell consumes the context column's motion without loading its controller up front. */
export interface DockMotion {
  mounted: boolean;
  attach(node: HTMLElement | null): void;
  layout(node: HTMLElement, open: boolean): void;
  exitStyle(): CSSProperties | undefined;
}

export const DockMotionContext = createContext<DockMotion | null>(null);
