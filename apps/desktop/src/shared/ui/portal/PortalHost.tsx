// The portal's containers in the transition layer root (design-system 7.1,
// 5.3.2, 5.3.9), in stacking order: the input shield (transparent, full
// viewport, shown by the engine from Commit to Settle), the portal container
// (every director's layers) and the keep container on top (the nav footer
// mirror). They render into P1C's transition root, `#hub-layer-transition`;
// only without a DOM (markup tests) do they render in place, inside a fixed
// host of their own. The experience switch appends its own shield to the
// same root during a switch; the switch gate keeps the two from running
// together. The engine shows and hides them by style writes, so a portal
// never re-renders this component. Mounting it connects the engine to the
// experience switch.

import { useLayoutEffect, useRef } from "react";
import { createPortal } from "react-dom";

import { installPortalDevHooks } from "../motion/frameLogger";
import { useLayerRoot } from "../overlay/useLayerRoot";
import { installPortalRuntime } from "./portalEngine";
import { setPortalHost } from "./portalStore";

export function PortalHost() {
  const shield = useRef<HTMLDivElement>(null);
  const root = useRef<HTMLDivElement>(null);
  const keep = useRef<HTMLDivElement>(null);
  const layerRoot = useLayerRoot("transition");

  useLayoutEffect(() => {
    installPortalRuntime();
    installPortalDevHooks();
    if (shield.current === null || root.current === null || keep.current === null) return undefined;
    setPortalHost({ shield: shield.current, root: root.current, keep: keep.current });
    return () => setPortalHost(null);
  }, []);

  const parts = (
    <>
      <div ref={shield} aria-hidden="true" data-scope="portal" data-part="shield" />
      <div ref={root} data-scope="portal" data-part="container" />
      <div ref={keep} data-scope="portal" data-part="keep" />
    </>
  );
  if (layerRoot !== null) return createPortal(parts, layerRoot);
  return (
    <div data-scope="portal" data-part="host">
      {parts}
    </div>
  );
}
