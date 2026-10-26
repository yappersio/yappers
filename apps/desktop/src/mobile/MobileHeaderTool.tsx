import { useContext, useLayoutEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { RegionHostsContext } from "../app/shell/RegionSlots";

/**
 * A page's own action in the phone app bar, before its end button (#24: Add person on People), the
 * way MobileHeaderPrimary places the page's identity: a slot of its own that only a shown owner keeps
 * in the bar, so a page hidden by React's Activity takes its action out with it. A `leading` tool
 * (a tab's search) goes before the others whatever order they mount in.
 */
export function MobileHeaderTool({ leading = false, children }: { leading?: boolean; children: ReactNode }) {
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
    if (leading) host.prepend(slot);
    else host.append(slot);
    return () => slot.remove();
  }, [host, slot, leading]);
  return host === null || slot === null ? null : createPortal(children, slot);
}
