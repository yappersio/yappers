// The app's layer scope (design-system 7.1, 7.2), its one live region
// (6.45), and its part in the experience switch (2.10) and the Space portals
// (5.3.2): at their Freeze or Commit every floating layer (menus, popovers,
// tooltips, hover cards, selects, comboboxes) closes, and no switch starts
// while a modal dialog is open. A modal stays registered until its exit has
// played, so the command palette's 140 ms exit finishes before a switch it
// asked for starts (10.12.3.1 rule 4).

import { useEffect, useMemo, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { registerSwitchGate, registerSwitchParticipant } from "../../theme/experienceSwitch";
import { registerPortalParticipant } from "../portal/portalEngine";
import { HubLiveRegion } from "../primitive/HubLiveRegion";
import { layerStack } from "./layerStack";
import { LayerScopeContext, resolveLayerRoot, type LayerRoots, type LayerScope } from "./useLayerRoot";

export function LayerProvider({ roots, children }: { roots?: LayerRoots; children: ReactNode }) {
  const scope = useMemo<LayerScope>(() => ({ modalDepth: 0, roots: roots ?? null }), [roots]);

  useEffect(() => {
    const closeFloating = () => layerStack.closeFloating("freeze");
    const stopSwitch = registerSwitchParticipant({ freeze: closeFloating });
    const stopPortal = registerPortalParticipant({ freeze: closeFloating });
    const stopGate = registerSwitchGate({
      blocked: () => layerStack.modalDepth() > 0,
      subscribe: (listener) => layerStack.subscribe(listener),
    });
    return () => {
      stopSwitch();
      stopPortal();
      stopGate();
    };
  }, []);

  const announceRoot = resolveLayerRoot(scope, "announce");
  return (
    <LayerScopeContext.Provider value={scope}>
      {children}
      {/* The app's one live region, outside every subtree a modal makes inert. */}
      {announceRoot !== null && createPortal(<HubLiveRegion />, announceRoot)}
    </LayerScopeContext.Provider>
  );
}

/** The scope of a modal dialog's subtree: its floating children portal into its root. */
export function ModalLayerScope({ depth, children }: { depth: 1 | 2; children: ReactNode }) {
  const scope = useMemo<LayerScope>(() => ({ modalDepth: depth, roots: null }), [depth]);
  return <LayerScopeContext.Provider value={scope}>{children}</LayerScopeContext.Provider>;
}
