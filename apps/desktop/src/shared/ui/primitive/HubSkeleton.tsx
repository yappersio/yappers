import { anatomyClass } from "../anatomy";
import type { ReactNode } from "react";

import { HubVisuallyHidden } from "./HubVisuallyHidden";

/** "avatar"/"control"/"panel" are the pre-rebuild shapes, kept as aliases of "circle"/"rect"/"rect". */
export type HubSkeletonShape = "line" | "avatar" | "control" | "panel" | "circle" | "rect" | "text";
export type HubSkeletonWidth = "short" | "medium" | "long" | "full";

export interface HubSkeletonProps {
  shape?: HubSkeletonShape;
  width?: HubSkeletonWidth;
  className?: string;
}

/**
 * One placeholder shape (design-system 6.31 `item`), matching the final
 * geometry it stands in for: `line` and `text` are one line box, `rect` a
 * control, `circle` a square avatar box; `width` is its inline size. The
 * legacy shapes keep their old geometry through `data-legacy-shape`. Used
 * bare (as before the rebuild) or grouped under `HubSkeletonGroup`, which
 * owns the one shared animation and the hidden "Loading" announcement for
 * its region.
 */
export function HubSkeleton({ shape = "line", width = "full", className }: HubSkeletonProps) {
  return (
    <span
      className={anatomyClass("skeleton", "item", ["hub-skeleton", `hub-skeleton-${shape}`, `hub-skeleton-${width}`, className].filter(Boolean).join(" "))}
      aria-hidden="true"
      data-scope="skeleton"
      data-part="item"
      data-shape={normalizeSkeletonShape(shape)}
      data-legacy-shape={shape === "avatar" || shape === "control" || shape === "panel" ? shape : undefined}
      data-width={width}
    />
  );
}

function normalizeSkeletonShape(shape: HubSkeletonShape): "line" | "circle" | "rect" | "text" {
  if (shape === "avatar") return "circle";
  if (shape === "control" || shape === "panel") return "rect";
  return shape;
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
      <HubVisuallyHidden>{label}</HubVisuallyHidden>
      {children}
    </span>
  );
}
