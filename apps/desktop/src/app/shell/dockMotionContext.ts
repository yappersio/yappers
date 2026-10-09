import { createContext, type CSSProperties } from "react";

/** The shell consumes motion ownership without importing a look's controller. */
export interface DockMotion {
  mounted: boolean;
  attach(node: HTMLElement | null): void;
  layout(node: HTMLElement, open: boolean): void;
  exitStyle(): CSSProperties | undefined;
}

export const HorizonDockMotionContext = createContext<DockMotion | null>(null);
