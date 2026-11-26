import { anatomyClass } from "../anatomy";
import type { ReactNode } from "react";

import { HubLoading } from "./HubLoading";

export type HubSkeletonShape = "line" | "circle" | "rect" | "text";
export type HubSkeletonWidth = "short" | "medium" | "long" | "full";

export interface HubSkeletonProps {
  shape?: HubSkeletonShape;
  width?: HubSkeletonWidth;
  className?: string;
}

/**
 * One placeholder shape (design-system 6.31 `item`), matching the final
 * geometry it stands in for: `line` and `text` are one line box, `rect` a
 * control, `circle` a square avatar box; `width` is its inline size. Used
 * bare or grouped under `HubSkeletonGroup`, which owns the one shared
 * animation and the hidden "Loading" announcement for its region.
 */
export function HubSkeleton({ shape = "line", width = "full", className }: HubSkeletonProps) {
  return (
    <span
      className={anatomyClass("skeleton", "item", ["hub-skeleton", `hub-skeleton-${shape}`, `hub-skeleton-${width}`, className].filter(Boolean).join(" "))}
      aria-hidden="true"
      data-scope="skeleton"
      data-part="item"
      data-shape={shape}
      data-width={width}
    />
  );
}

export interface HubSkeletonGroupProps {
  /** The hidden "Loading" label announced for this region (design-system 6.31). */
  label: string;
  children: ReactNode;
  className?: string;
}

/** Wraps several `HubSkeleton` items so they share one opacity loop and one `aria-busy` region. */
export function HubSkeletonGroup({ label, children, className }: HubSkeletonGroupProps) {
  return (
    <span className={anatomyClass("skeleton", "group", ["hub-skeleton-group", className].filter(Boolean).join(" "))} aria-busy="true" data-scope="skeleton" data-part="group">
      <HubLoading size="panel" label={label}>{children}</HubLoading>
    </span>
  );
}
