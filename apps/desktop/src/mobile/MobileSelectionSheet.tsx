import { CloseIcon } from "../shared/ui/icons/HubIcons";
import { useLayoutEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { useLayer } from "../shared/ui/overlay/layerStack";
import { useLayerRoot } from "../shared/ui/overlay/useLayerRoot";
import { playMorph } from "../shared/ui/overlay/useHubFloating";
import { useMobileCopy } from "./mobileCopy";
import "./MobileMenu.css";
import "./MobileSelectionSheet.css";

export function MobileSelectionSheet({ id, label, opener, onClose, actions, children }: {
  id: string; label: string; opener: HTMLElement | null; onClose(): void;
  /** Controls the header holds between the title and Close. */
  actions?: ReactNode;
  children: ReactNode;
}) {
  const root = useLayerRoot("modal");
  const surface = useRef<HTMLDivElement>(null);
  const copy = useMobileCopy();
  useLayer(true, { kind: "sheet", modal: true, element: () => surface.current, onDismiss: onClose, opener, returnFocus: true });
  useLayoutEffect(() => {
    const element = surface.current;
    const morph = element && opener ? playMorph(element, opener.getBoundingClientRect()) : null;
    const target = surface.current?.querySelector<HTMLElement>('[data-selection-search]')
      ?? surface.current?.querySelector<HTMLElement>('[aria-selected="true"]:not([aria-disabled="true"])')
      ?? surface.current?.querySelector<HTMLElement>('[role="option"]:not([aria-disabled="true"])');
    (target ?? surface.current)?.focus({ preventScroll: true });
    target?.scrollIntoView({ block: "nearest" });
    return () => morph?.cancel();
  }, []);
  const content = <div className="mobile-menu-overlay mobile-selection-overlay" data-mobile-layer="sheet">
    <button className="mobile-menu-scrim" type="button" aria-label={copy.close} tabIndex={-1} onClick={onClose} />
    <div ref={surface} id={id} role="dialog" aria-modal="true" aria-label={label} tabIndex={-1} className="mobile-menu-sheet mobile-selection-sheet">
      <header><h2>{label}</h2>{actions !== undefined && <div className="mobile-selection-actions">{actions}</div>}<button type="button" className="mobile-selection-close" aria-label={copy.close} onClick={onClose}><CloseIcon aria-hidden="true" size={22} /></button></header>
      {children}
    </div>
  </div>;
  return root === null ? content : createPortal(content, root);
}
