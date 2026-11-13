import { useContext, useLayoutEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { RegionHostsContext } from "../app/shell/RegionSlots";

/**
 * A page's own action in the phone app bar, left of the shell's search and bell (#24: Add person on
 * People, m27): a slot of its own that only a shown owner keeps in the bar, so a page hidden by
 * React's Activity takes its action out with it.
 */
export function MobileHeaderTool({ children }: { children: ReactNode }) {
  const hosts = useContext(RegionHostsContext);
  const host = hosts?.mobileTools ?? null;
  const [slot] = useState(() => {
    if (typeof document === "undefined") return null;
    const element = document.createElement("div");
    element.style.display = "contents";
    return element;
  });
  useLayoutEffect(() => {
    if (host === null || slot === null) return undefined;
    host.append(slot);
    return () => slot.remove();
  }, [host, slot]);
  return host === null || slot === null ? null : createPortal(children, slot);
}
