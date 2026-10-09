import { useContext, useLayoutEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { RegionHostsContext } from "../app/shell/RegionSlots";

/**
 * The feature's primary identity in the single mobile app bar. A hidden `<Activity>` (the Space
 * scene just left) keeps its portals mounted and visible, so the identity renders into a slot of
 * its own that only a shown owner keeps in the bar: layout effects stop as the owner hides, and
 * the slot leaves the bar in that same commit, its content and state kept for the way back.
 */
export function MobileHeaderPrimary({ children }: { children: ReactNode }) {
  const hosts = useContext(RegionHostsContext);
  const host = hosts?.mobilePrimary ?? null;
  // No document while rendering to a string (tests, prerender): nothing to portal into then.
  const [slot] = useState(() => {
    if (typeof document === "undefined") return null;
    const element = document.createElement("div");
    element.className = "mobile-header-primary-slot";
    return element;
  });
  useLayoutEffect(() => {
    if (host === null || slot === null) return undefined;
    host.append(slot);
    return () => slot.remove();
  }, [host, slot]);
  return host === null || slot === null ? null : createPortal(children, slot);
}
