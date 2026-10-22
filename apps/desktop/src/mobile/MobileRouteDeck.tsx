import { Activity, Profiler, useContext, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { UNSAFE_LocationContext, useLocation, useOutlet } from "react-router";
import { RegionHostsContext, ScenePlacementContext, type RegionHosts } from "../app/shell/RegionSlots";
import { activeMobileMotion } from "../shared/theme/mobileKit";

// The four bottom-navigation roots, as MobileShell's `tabRoot` names them; Home and Activity are
// pushed pages.
const tabPaths = new Set(["/people", "/messages", "/messages/classic", "/spaces", "/settings"]);
type Entry = { key: string; outlet: ReactNode; location: React.ContextType<typeof UNSAFE_LocationContext>; hosts: RegionHosts };
function hostsFor(parent: RegionHosts): RegionHosts {
  return Object.fromEntries(Object.entries(parent).map(([name]) => {
    const host = document.createElement("div");
    host.dataset.mobileRetainedRegion = name;
    return [name, host];
  })) as unknown as RegionHosts;
}

/** Four bounded tab trees keep their DOM/state; hidden Effects and slot registrations stop. */
export function MobileRouteDeck({ accountId }: { accountId: string }) {
  const outlet = useOutlet();
  const location = useContext(UNSAFE_LocationContext);
  const path = useLocation().pathname;
  const parent = useContext(RegionHostsContext);
  const placement = useContext(ScenePlacementContext);
  const slot = tabPaths.has(path) ? path.startsWith("/messages") ? "/messages" : path : "page";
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
  const animation = useRef<Animation | null>(null);
  useLayoutEffect(() => { scrolls.current.clear(); previous.current = null; animation.current?.cancel(); }, [accountId]);
  useLayoutEffect(() => {
    const markPop = () => { pop.current = true; };
    window.addEventListener("hub:mobile-pop", markPop);
    return () => { window.removeEventListener("hub:mobile-pop", markPop); animation.current?.cancel(); };
  }, []);
  useLayoutEffect(() => {
    if (!parent) return;
    for (const [name, host] of Object.entries(current.hosts)) parent[name as keyof RegionHosts]?.replaceChildren(host);
    // The stage's ref attaches after this child's first layout effect: the first route is still
    // recorded, so the next one enters with its motion. This is the only route entrance.
    const stage = placement?.stage.current;
    if (previous.current !== path) {
      animation.current?.cancel();
      if (stage) {
        stage.scrollTop = scrolls.current.get(scrollKey) ?? 0;
        const reduced = document.documentElement.dataset.hubMotion === "reduced" || matchMedia("(prefers-reduced-motion: reduce)").matches;
        if (previous.current && !reduced) {
          // The applied look's mobile motion: a tab settles in place, a page pushes or pops.
          const motion = activeMobileMotion();
          const tab = tabPaths.has(path);
          animation.current = stage.animate(tab ? motion.tab : pop.current ? motion.pop : motion.push,
            { duration: tab ? motion.durations.tab : motion.durations.route, easing: motion.easing });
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
