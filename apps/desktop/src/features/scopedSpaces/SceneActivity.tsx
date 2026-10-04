import { Activity, createContext, useCallback, useContext, useLayoutEffect, useState, type ReactNode } from "react";

import { RegionHostsContext, ScenePlacementContext, useShellMetrics } from "../../app/shell/RegionSlots";
import { anatomyClass } from "../../shared/ui/anatomy";
import { layerRootId } from "../../shared/ui/overlay/useLayerRoot";
import { createSceneParking, sceneTargets, SCENE_REGIONS, type SceneParking } from "./sceneParking";

export const SceneHostsContext = createContext<{ parking: SceneParking; stage: HTMLElement | null } | null>(null);

/** React hides only this first host; its logical portal children live in external regional hosts. */
export function ScenePresentation({ children }: { children: ReactNode }) {
  return <div data-scope="space-scene" data-part="activity-sentinel"
    className={anatomyClass("space-scene", "activity-sentinel")}>{children}</div>;
}

/** Host ownership remains live outside hidden Activity; all scene effects and refs stay inside it. */
export function SceneActivity({ identity, active, children }: { identity: string; active: boolean; children: ReactNode }) {
  const shell = useContext(RegionHostsContext);
  const placement = useContext(ScenePlacementContext);
  const metrics = useShellMetrics();
  const [parking] = useState(() => shell === null || placement === null ? null : createSceneParking(identity));
  const [mounted, setMounted] = useState<{ parking: SceneParking; stage: HTMLElement | null } | null>(null);
  const attachOwner = useCallback((fallback: HTMLDivElement | null) => {
    if (parking === null || shell === null || placement === null || fallback === null) return undefined;
    let current = true;
    const root = fallback.closest<HTMLElement>('.hub-scope-shell.hub-part-root');
    const moving = () => root !== null && (root.dataset.contextMotion === "busy" ||
      root.querySelector('[data-context-motion="busy"]') !== null);
    const affected = (region: string) => region === "stage" || region === "stageHeader" || region === "context";
    let wasMoving = moving();
    const observed = new Set<HTMLElement>();
    const observer = new ResizeObserver((entries) => {
      if (!current) return;
      const targets = sceneTargets(shell, placement);
      for (const entry of entries) for (const region of SCENE_REGIONS) {
        const target = targets[region];
        if (target?.bounds === entry.target && !(affected(region) && moving())) {
          parking.measure(region, target.bounds, entry.contentRect.width, entry.contentRect.height);
        }
      }
    });
    const refresh = () => {
      if (!current) return;
      const targets = sceneTargets(shell, placement);
      parking.reconcile(targets);
      const busy = moving();
      for (const region of SCENE_REGIONS) {
        const target = targets[region];
        if (target === undefined || !affected(region)) continue;
        if (busy) parking.measure(region, target.bounds, 0, 0);
        else if (wasMoving) { observer.unobserve(target.bounds); observed.delete(target.bounds); }
      }
      wasMoving = busy;
      const next = new Set(SCENE_REGIONS.flatMap((region) => {
        const target = targets[region]; return target === undefined ? [] : [target.bounds];
      }));
      for (const element of observed) if (!next.has(element)) { observer.unobserve(element); observed.delete(element); }
      for (const element of next) if (!observed.has(element)) { observer.observe(element); observed.add(element); }
      const stage = placement.stage.current;
      // The owner ref can attach before its stage ancestor's ref. Do not run visible leaf effects detached.
      if (stage !== null) setMounted((previous) => previous?.parking === parking && previous.stage === stage
        ? previous : { parking, stage });
    };
    parking.connect(sceneTargets(shell, placement), fallback);
    refresh();
    queueMicrotask(refresh);
    const remember = (event: Event) => {
      if (!current || !(event.target instanceof Element)) return;
      const host = event.target.closest<HTMLElement>('.hub-scope-space-scene.hub-part-host');
      const region = SCENE_REGIONS.find((candidate) => candidate === host?.dataset.region);
      // Only this exact current adopted region records state; no hidden leaf work or React scroll update.
      if (region !== undefined && parking.hosts[region] === host) parking.remember(region);
    };
    const doc = fallback.ownerDocument;
    doc.addEventListener("scroll", remember, { capture: true, passive: true });
    doc.addEventListener("focusin", remember);
    // Shell slots move when a look or context presentation changes. Only connection identity is read here.
    const mutations = new MutationObserver(refresh);
    if (root !== null) mutations.observe(root, { childList: true, subtree: true,
      attributes: true, attributeFilter: ["data-context-motion"] });
    // Overlay context lives outside the shell tree in this already-created persistent layer.
    const sheets = doc.getElementById(layerRootId("sheet"));
    if (sheets !== null) mutations.observe(sheets, { childList: true, subtree: true });
    return () => {
      current = false;
      mutations.disconnect();
      observer.disconnect();
      doc.removeEventListener("scroll", remember, true);
      doc.removeEventListener("focusin", remember);
      parking.disconnect();
    };
  }, [parking, placement, shell]);

  // Responsive shell state may change without moving a host; RO provides the new dimensions.
  useLayoutEffect(() => {
    if (parking !== null && shell !== null && placement !== null) parking.reconcile(sceneTargets(shell, placement));
  }, [metrics, parking, placement, shell]);

  return <>
    {parking !== null && <div ref={attachOwner} data-scope="space-scene" data-part="parking-owner" inert aria-hidden="true"
      className={anatomyClass("space-scene", "parking-owner")} />}
    <SceneHostsContext.Provider value={mounted}>
      <Activity mode={active ? "visible" : "hidden"}>
        {parking === null || mounted !== null ? children : null}
      </Activity>
    </SceneHostsContext.Provider>
  </>;
}
