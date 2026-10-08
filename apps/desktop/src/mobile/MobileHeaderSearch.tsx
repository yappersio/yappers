import { createContext, useContext, useLayoutEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { RegionHostsContext } from "../app/shell/RegionSlots";
import { useMobileLayer } from "./useMobileLayer";

export interface MobileHeaderSearchState { open: boolean; close(): void }
export const MobileHeaderSearchContext = createContext<{ register(state: MobileHeaderSearchState): () => void } | null>(null);

/** Moves the existing feature search owner into the native app bar. */
export function MobileHeaderSearch({ open, onClose, children }: { open: boolean; onClose(): void; children: ReactNode }) {
  const host = useContext(RegionHostsContext)?.mobileSearch;
  const control = useContext(MobileHeaderSearchContext);
  const close = useRef(onClose);
  close.current = onClose;
  useLayoutEffect(() => {
    if (!host || !control) return;
    return control.register({ open, close: () => close.current() });
  }, [host, control, open]);
  useMobileLayer(Boolean(host) && open, () => close.current());
  return host ? createPortal(children, host) : <>{children}</>;
}
