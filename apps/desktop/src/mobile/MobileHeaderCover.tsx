import { useContext, useLayoutEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { RegionHostsContext } from "../app/shell/RegionSlots";

/**
 * A picture behind the whole phone app bar (a channel's cover): it renders into a slot of its own
 * in the bar's cover host, which only a shown owner keeps, as `MobileHeaderPrimary` does for the
 * identity. The slot fills the bar and sits under its buttons, so the bar keeps its height.
 */
export function MobileHeaderCover({ children }: { children: ReactNode }) {
  const hosts = useContext(RegionHostsContext);
  const host = hosts?.mobileCover ?? null;
  // No document while rendering to a string (tests, prerender): nothing to portal into then.
  const [slot] = useState(() => {
    if (typeof document === "undefined") return null;
    const element = document.createElement("div");
    element.className = "mobile-header-cover-slot";
    return element;
  });
  useLayoutEffect(() => {
    if (host === null || slot === null) return undefined;
    host.append(slot);
    return () => slot.remove();
  }, [host, slot]);
  return host === null || slot === null ? null : createPortal(children, slot);
}
