import { useContext, type HTMLAttributes } from "react";
import { createPortal } from "react-dom";
import { RegionHostsContext } from "../app/shell/RegionSlots";

/** Existing feature actions stay intact, placed in the mobile details drawer. */
export function MobileHeaderActions(props: HTMLAttributes<HTMLDivElement>) {
  const hosts = useContext(RegionHostsContext);
  const actions = <div {...props} />;
  return hosts?.mobileActions ? createPortal(actions, hosts.mobileActions) : actions;
}
