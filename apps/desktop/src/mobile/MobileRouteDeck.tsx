import { Activity, Profiler, useContext, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { UNSAFE_LocationContext, useLocation, useOutlet } from "react-router";
import { RegionHostsContext, ScenePlacementContext, type RegionHosts } from "../app/shell/RegionSlots";
import { useOptionalDecor } from "../shared/theme/decorSlots";
import { activeMobileMotion } from "../shared/theme/mobileKit";
import { contentLayers } from "../shared/ui/motion/contentLayers";
import { mobileSpaceSwitchActive } from "./mobileSpaceSwitch";
import { mobileTabPaths } from "./useMobileLayer";

type Entry = { key: string; outlet: ReactNode; location: React.ContextType<typeof UNSAFE_LocationContext>; hosts: RegionHosts };
function hostsFor(parent: RegionHosts): RegionHosts {
  return Object.fromEntries(Object.entries(parent).map(([name]) => {
    const host = document.createElement("div");
    host.dataset.mobileRetainedRegion = name;
    return [name, host];
  })) as unknown as RegionHosts;
}

/** Five bounded tab trees keep their DOM/state; hidden Effects and slot registrations stop. */
export function MobileRouteDeck({ accountId }: { accountId: string }) {
  const outlet = useOutlet();
  const Shader = useOptionalDecor("ShaderLayer");
  const location = useContext(UNSAFE_LocationContext);
  const path = useLocation().pathname;
  const parent = useContext(RegionHostsContext);
  const placement = useContext(ScenePlacementContext);
  const slot = mobileTabPaths.has(path) ? path.startsWith("/messages") ? "/messages" : path : "page";
  const scrollKey = slot === "page" ? path : slot;
  const [cache, setCache] = useState<{ accountId: string; entries: Entry[] }>({ accountId, entries: [] });
  const retained = cache.accountId === accountId ? cache.entries : [];
  const existing = retained.find(entry => entry.key === slot);
  const current: Entry = { key: slot, outlet, location, hosts: existing?.hosts ?? hostsFor(parent!) };
  // Derived render state avoids a commit with no matching route while preserving each tab's identity.
  const entries = [...retained.filter(entry => entry.key !== slot && entry.key !== "page"), current];
  if (!existing || existing.outlet !== outlet || existing.location !== location || cache.accountId !== accountId) {
    setCache({ accountId, entries });
  }
  const previous = useRef<string | null>(null);
  const scrolls = useRef(new Map<string, number>());
  const pop = useRef(false);
  const animations = useRef<Animation[]>([]);
  const cancel = () => { for (const animation of animations.current.splice(0)) animation.cancel(); };
  useLayoutEffect(() => { scrolls.current.clear(); previous.current = null; cancel(); }, [accountId]);
  useLayoutEffect(() => {
    const markPop = () => { pop.current = true; };
    window.addEventListener("hub:mobile-pop", markPop);
    return () => { window.removeEventListener("hub:mobile-pop", markPop); cancel(); };
  }, []);
  useLayoutEffect(() => {
    if (!parent) return;
    for (const [name, host] of Object.entries(current.hosts)) parent[name as keyof RegionHosts]?.replaceChildren(host);
    // The stage's ref attaches after this child's first layout effect: the first route is still
    // recorded, so the next one enters with its motion. This is the only route entrance.
    const stage = placement?.stage.current;
    if (previous.current !== path) {
      cancel();
      if (stage) {
        stage.scrollTop = scrolls.current.get(scrollKey) ?? 0;
        const reduced = document.documentElement.dataset.hubMotion === "reduced" || matchMedia("(prefers-reduced-motion: reduce)").matches;
        if (previous.current && !reduced && !Shader && !mobileSpaceSwitchActive()) {
          // The applied look's mobile motion: a tab settles in place, a page pushes or pops. A tab's
          // settle plays on its content only: its cards and paper are there at once, as at rest, so
          // a fade never shows the look's backdrop through them (contentLayers.ts).
          const motion = activeMobileMotion();
          const tab = mobileTabPaths.has(path);
          const timing = { duration: tab ? motion.durations.tab : motion.durations.route, easing: motion.easing };
          const targets = tab ? contentLayers(stage).map((layer) => layer.node) : [stage];
          if (!tab) stage.style.willChange = "transform";
          const playing = targets.map((target) => target.animate(tab ? motion.tab : pop.current ? motion.pop : motion.push, timing));
          animations.current = playing;
          void Promise.allSettled(playing.map((animation) => animation.finished)).then(() => {
            if (animations.current === playing) {
              animations.current = [];
              stage.style.willChange = "";
            }
          });
        }
      }
      previous.current = path; pop.current = false;
      window.dispatchEvent(new CustomEvent("hub:mobile-route", { detail: path }));
    }
    return () => { if (stage) scrolls.current.set(scrollKey, stage.scrollTop); };
  }, [accountId, current.hosts, path, parent, placement, slot, scrollKey]);

  function measure(id: string, phase: string, duration: number) {
    if (!import.meta.env.DEV) return;
    const debug = window as Window & { __HUB_MOBILE_RENDERS__?: Record<string, { mounts: number; updates: number; totalMs: number }> };
    const stats = debug.__HUB_MOBILE_RENDERS__ ??= {};
    const record = stats[id] ??= { mounts: 0, updates: 0, totalMs: 0 };
    if (phase === "mount") record.mounts += 1; else record.updates += 1;
    record.totalMs += duration;
  }
  return <>{entries.map(entry => <Activity key={`${accountId}:${entry.key}`} mode={entry.key === slot ? "visible" : "hidden"}>
    <UNSAFE_LocationContext.Provider value={entry.location}>
      <RegionHostsContext.Provider value={entry.hosts}>
        {import.meta.env.DEV ? <Profiler id={entry.key} onRender={measure}>{entry.outlet}</Profiler> : entry.outlet}
      </RegionHostsContext.Provider>
    </UNSAFE_LocationContext.Provider>
  </Activity>)}</>;
}
