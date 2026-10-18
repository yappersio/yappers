import { useContext, useLayoutEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { RegionHostsContext } from "../app/shell/RegionSlots";

/**
 * A page's own action in the phone app bar, before its end button (#24: Add person on People), the
 * way MobileHeaderPrimary places the page's identity: a slot of its own that only a shown owner keeps
 * in the bar, so a page hidden by React's Activity takes its action out with it.
 */
export function MobileHeaderTool({ children }: { children: ReactNode }) {
  const hosts = useContext(RegionHostsContext);
  const host = hosts?.mobileTools ?? null;
  const [slot] = useState(() => (typeof document === "undefined" ? null : document.createElement("div")));
  useLayoutEffect(() => {
    if (host === null || slot === null) return undefined;
    host.append(slot);
    return () => slot.remove();
  }, [host, slot]);
  return host === null || slot === null ? null : createPortal(children, slot);
}
