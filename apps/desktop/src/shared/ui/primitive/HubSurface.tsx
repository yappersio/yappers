import type { ElementType, HTMLAttributes, ReactNode } from "react";

export type HubSurfaceMaterial = "solid" | "raised" | "glass" | "overlay";

export interface HubSurfaceProps extends HTMLAttributes<HTMLElement> {
  as?: ElementType;
  material?: HubSurfaceMaterial;
  header?: ReactNode;
  footer?: ReactNode;
  children?: ReactNode;
}

/**
 * The generic content surface (design-system 6.43; was `SolidSurface` /
 * `GlassSurface`, design-system Appendix C -- see `guards/deprecations.ts`).
 * `glass` uses the look's material tier (2.11: baked, never an animated
 * `backdrop-filter`, except the two regions the tier allows); frames and
 * corner decoration come from the skin's `::before`/`::after` shape recipe
 * (2.5), the same mechanism every other component uses, so the root stays a
 * single, unclipped element.
 */
export function HubSurface({
  as: Element = "div",
  material = "solid",
  header,
  footer,
  children,
  className,
  ...props
}: HubSurfaceProps) {
  return (
    <Element
      className={["hub-surface", className].filter(Boolean).join(" ")}
      data-scope="surface"
      data-part="root"
      data-material={material}
      {...props}
    >
      {header !== undefined && (
        <div data-scope="surface" data-part="header">
          {header}
        </div>
      )}
      <div data-scope="surface" data-part="body">
        {children}
      </div>
      {footer !== undefined && (
        <div data-scope="surface" data-part="footer">
          {footer}
        </div>
      )}
    </Element>
  );
}
