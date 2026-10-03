import type { MouseEventHandler, ReactNode } from "react";
import { NavLink } from "react-router";

import { SlidingIndicator } from "./HubSegmented";

export interface HubNavItemProps {
  to: string;
  /**
   * Router history state to carry with the navigation (for example
   * `productLocationState`). Omitting this on an app route drops the
   * account id from `location.state`, which the shell reads to guard
   * every route: without it, the next render treats the navigation as
   * a different account and bounces to Home.
   */
  state?: unknown;
  icon?: ReactNode;
  label: ReactNode;
  meta?: ReactNode;
  end?: ReactNode;
  /** Shares one sliding selection highlight across the nav list (design-system 6.36). */
  layoutId?: string;
  className?: string;
  onClick?: MouseEventHandler<HTMLAnchorElement>;
}

/**
 * A router `NavLink` in `HubListRow`'s anatomy (design-system 6.36).
 * `NavLink` sets `aria-current="page"` itself when active; the anatomy hooks
 * live on an inner part so this stays safe to style without touching the
 * router's own element.
 */
export function HubNavItem({ to, state, icon, label, meta, end, layoutId, className, onClick }: HubNavItemProps) {
  return (
    <NavLink
      to={to}
      state={state}
      onClick={onClick}
      className={({ isActive }) => ["hub-nav-item", isActive ? "hub-nav-item-active" : null, className].filter(Boolean).join(" ")}
    >
      {({ isActive }) => (
        <span data-scope="nav-item" data-part="root" data-selected={isActive ? "" : undefined} className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-root">
          {icon !== undefined && (
            <span data-scope="nav-item" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-icon">
              {icon}
            </span>
          )}
          <span data-scope="nav-item" data-part="label" data-type="nav-item" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-label">
            {label}
          </span>
          {meta !== undefined && (
            <span data-scope="nav-item" data-part="meta" data-type="meta" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-meta">
              {meta}
            </span>
          )}
          {end !== undefined && (
            <span data-scope="nav-item" data-part="end" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-end">
              {end}
            </span>
          )}
          {isActive && layoutId !== undefined && (
            <SlidingIndicator group={layoutId} data-scope="nav-item" data-part="selection" aria-hidden="true" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-selection" />
          )}
        </span>
      )}
    </NavLink>
  );
}
