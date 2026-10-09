import { useContext, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { RegionHostsContext } from "../app/shell/RegionSlots";

/** The feature's primary identity in the single mobile app bar. */
export function MobileHeaderPrimary({ children }: { children: ReactNode }) {
  const hosts = useContext(RegionHostsContext);
  return hosts?.mobilePrimary ? createPortal(children, hosts.mobilePrimary) : null;
}
