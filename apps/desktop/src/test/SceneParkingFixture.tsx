// Dev-only genuine renderer regression for the production SceneActivity/sceneParking helpers.
// The preview driver separately visits the real Spaces route; these counters are not mocked effects.
import { Suspense, startTransition, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, version } from "react";
import { createPortal } from "react-dom";
import { RegionHostsContext, ScenePlacementContext, type RegionHosts } from "../app/shell/RegionSlots";
import { mountHost } from "../app/shell/NavColumn";
import { SceneActivity, SceneHostsContext, ScenePresentation } from "../features/scopedSpaces/SceneActivity";
import { SCENE_REGIONS, type SceneRegion } from "../features/scopedSpaces/sceneParking";
import { anatomyClass, syncAnatomy } from "../shared/ui/anatomy";

type Counters = { layout: number; layoutCleanup: number; passive: number; passiveCleanup: number;
  refs: number; refCleanup: number; timer: number; observer: number; shortcut: number };
const counters = new Map<string, Counters>();
const ids = new WeakMap<Node, number>();
let nextId = 1;
function nodeId(node: Node | null): number | null {
  if (node === null) return null;
  let id = ids.get(node);
  if (id === undefined) { id = nextId++; ids.set(node, id); }
  return id;
}
function metric(key: string) {
  let result = counters.get(key);
  if (result === undefined) {
    result = { layout: 0, layoutCleanup: 0, passive: 0, passiveCleanup: 0, refs: 0, refCleanup: 0,
      timer: 0, observer: 0, shortcut: 0 };
    counters.set(key, result);
  }
  return result;
}

function Probe({ identity, region }: { identity: string; region: SceneRegion }) {
  const key = `${identity}:${region}`;
  const count = metric(key);
  const [draft, setDraft] = useState("");
  const [clicks, setClicks] = useState(0);
  const ref = useCallback((node: HTMLDivElement | null) => {
    if (node === null) return undefined;
    count.refs++;
    return () => { count.refCleanup++; };
  }, [count]);
  useLayoutEffect(() => {
    count.layout++;
    const observer = new ResizeObserver(() => { count.observer++; });
    const witness = document.querySelector(`[data-parking-witness="${region}"]`);
    if (witness !== null) observer.observe(witness);
    const shortcut = (event: KeyboardEvent) => { if (event.key === "F9") count.shortcut++; };
    document.addEventListener("keydown", shortcut);
    return () => { observer.disconnect(); document.removeEventListener("keydown", shortcut); count.layoutCleanup++; };
  }, [count, region]);
  useEffect(() => {
    count.passive++;
    const timer = window.setInterval(() => { count.timer++; }, 40);
    return () => { window.clearInterval(timer); count.passiveCleanup++; };
  }, [count]);
  return <div ref={ref} data-parking-probe={key} data-clicks={clicks} style={{ minHeight: 0, overflow: "auto" }}>
    <label>{key}<input aria-label={key} value={draft} onChange={(event) => setDraft(event.currentTarget.value)} /></label>
    <button type="button" onClick={() => setClicks((value) => value + 1)}>Increment {key}</button>
    {region === "stage" && <div data-parking-scroll={identity} style={{ height: 120, overflow: "auto" }}>
      {Array.from({ length: 30 }, (_, index) => <p key={index}>Retained row {index + 1}</p>)}
    </div>}
  </div>;
}

function Adopt({ region }: { region: SceneRegion }) {
  const owner = useContext(SceneHostsContext);
  const ref = useCallback((node: HTMLDivElement | null) => {
    if (node === null || owner === null) return undefined;
    return owner.parking.adopt(region, node);
  }, [owner, region]);
  return <div ref={ref} style={{ display: "contents" }} />;
}

function FixtureScene({ identity, active }: { identity: string; active: boolean }) {
  const owner = useContext(SceneHostsContext);
  const shell = useContext(RegionHostsContext);
  if (owner === null || shell === null || owner.stage === null) return null;
  const parents = { ...shell, stage: owner.stage };
  return <>
    <ScenePresentation>
      {active && SCENE_REGIONS.map((region) => createPortal(<Adopt region={region} />, parents[region], `adopt:${region}`))}
      {SCENE_REGIONS.map((region) => createPortal(<Probe identity={identity} region={region} />,
        owner.parking.hosts[region], region))}
    </ScenePresentation>
    {/* A nonregional portal branch must retain React's ordinary hidden behavior. */}
    {identity.endsWith(":A") && <div data-parking-dialog={identity} role="dialog" aria-label="Fixture modal branch">
      Modal sibling
    </div>}
  </>;
}

const blocked = new Promise<never>(() => undefined);
function AbandonedDestination({ pending }: { pending: boolean }) {
  if (pending) throw blocked;
  return <SceneActivity identity="abandoned:E" active={false}><FixtureScene identity="abandoned:E" active={false} /></SceneActivity>;
}

function snapshot() {
  const regions = [...document.querySelectorAll<HTMLElement>('.hub-scope-space-scene.hub-part-host')].map((host) => {
    const frame = document.querySelector<HTMLElement>(`.hub-scope-space-scene.hub-part-parked-frame[data-scene="${host.dataset.scene}"][data-region="${host.dataset.region}"]`);
    const probe = host.querySelector<HTMLElement>("[data-parking-probe]");
    const input = probe?.querySelector<HTMLInputElement>("input") ?? null;
    const rect = frame?.getBoundingClientRect();
    const key = `${host.dataset.scene}:${host.dataset.region}`;
    return {
      key, host: nodeId(host), frame: nodeId(frame), probe: nodeId(probe), input: nodeId(input),
      connected: host.isConnected, parked: host.parentElement === frame,
      display: getComputedStyle(host).display, inlineDisplay: host.style.display,
      contentVisibility: frame === null ? null : getComputedStyle(frame).contentVisibility,
      inert: frame?.inert, ariaHidden: frame?.getAttribute("aria-hidden"), nativeHidden: frame?.hidden,
      width: rect?.width, height: rect?.height, bounds: frame?.dataset.bounds,
      parentScope: frame?.parentElement?.dataset.scope, parentPart: frame?.parentElement?.dataset.part,
      draft: input?.value, clicks: probe?.dataset.clicks, metric: { ...metric(key) },
    };
  });
  return { regions, sentinels: [...document.querySelectorAll<HTMLElement>(".hub-scope-space-scene.hub-part-activity-sentinel")]
    .map((node) => ({ display: getComputedStyle(node).display, inline: node.style.display, priority: node.style.getPropertyPriority("display") })),
    allMetrics: Object.fromEntries([...counters].map(([key, value]) => [key, { ...value }])) };
}

type FixtureApi = { ready: boolean; reactVersion: string; development: boolean; snapshot: typeof snapshot;
  select(space: string): void; revoke(space: string): void; switchAccount(): void; resize(): void;
  startMotion(): void; finishMotion(): void; interrupt(): void; abandon(): void };
declare global { interface Window { __SCENE_PARKING_FIXTURE__?: FixtureApi } }

export function SceneParkingFixture() {
  const [shell] = useState<RegionHosts>(() => {
    const host = (part: string) => {
      const element = document.createElement("div"); element.dataset.scope = "shell"; element.dataset.part = part;
      syncAnatomy(element); return element;
    };
    return { navHeader: host("nav-header-slot"), nav: host("nav-slot"), stageHeader: host("stage-header-slot"),
      stageNotice: host("stage-notice-slot"), context: host("context-slot") };
  });
  const navHeader = useRef<HTMLDivElement | null>(null);
  const nav = useRef<HTMLDivElement | null>(null);
  const stage = useRef<HTMLDivElement | null>(null);
  const placement = useMemo(() => ({ navHeader, nav, stage }), []);
  const [account, setAccount] = useState("fixture1");
  const [active, setActive] = useState("A");
  const [recent, setRecent] = useState(["A", "B", "C"]);
  const [revoked, setRevoked] = useState<string[]>([]);
  const [width, setWidth] = useState(0);
  const [interrupted, setInterrupted] = useState(false);
  const [pending, setPending] = useState(false);
  const [motion, setMotion] = useState(false);
  const api = useMemo<FixtureApi>(() => ({ ready: false, reactVersion: version, development: import.meta.env.DEV, snapshot,
    select(space) { if (revoked.includes(space)) return; setActive(space); setRecent((old) => [space, ...old.filter((id) => id !== space)].slice(0, 3)); },
    revoke(space) { setRevoked((old) => [...old, space]); setRecent((old) => old.filter((id) => id !== space)); },
    switchAccount() { setAccount((old) => old === "fixture1" ? "fixture2" : "fixture1"); },
    resize() { setWidth((old) => old + 10); },
    startMotion() { setMotion(true); }, finishMotion() { setMotion(false); },
    interrupt() { startTransition(() => { setPending(true); setInterrupted(true); }); },
    abandon() { setInterrupted(false); setPending(false); },
  }), [revoked]);
  useLayoutEffect(() => { api.ready = true; window.__SCENE_PARKING_FIXTURE__ = api;
    return () => { api.ready = false; if (window.__SCENE_PARKING_FIXTURE__ === api) delete window.__SCENE_PARKING_FIXTURE__; };
  }, [api]);
  const cls = (part: string) => anatomyClass("shell", part);
  return <RegionHostsContext.Provider value={shell}><ScenePlacementContext.Provider value={placement}>
    <div data-scope="shell" data-part="root" data-context-motion={motion ? "busy" : undefined} className={cls("root")}>
      <div style={{ position: "absolute", inset: 20, display: "grid", gridTemplateColumns: `minmax(180px, ${260 + width}px) minmax(320px, 1fr) 240px`, gridTemplateRows: "100px minmax(0, 1fr)", gap: 12 }}>
        <div ref={navHeader} data-scope="shell" data-part="nav-header" className={cls("nav-header")}><div ref={mountHost(shell.navHeader)} /></div>
        <div data-scope="shell" data-part="stage-header" className={cls("stage-header")}><div ref={mountHost(shell.stageHeader)} /></div>
        <div style={{ display: "grid", gridRow: "1 / 3", gridColumn: 3 }} data-scope="shell" data-part="context-content" className={cls("context-content")}><div ref={mountHost(shell.context)} /></div>
        <div ref={nav} data-scope="shell" data-part="nav-content" className={cls("nav-content")}><div ref={mountHost(shell.nav)} /></div>
        <div ref={stage} data-scope="shell" data-part="stage-content" className={cls("stage-content")}/>
      </div>
      {recent.filter((id) => !revoked.includes(id)).map((id) => <SceneActivity key={`${account}:${id}`}
        identity={`${account}:${id}`} active={active === id}><FixtureScene identity={`${account}:${id}`} active={active === id}/></SceneActivity>)}
      <Suspense fallback={null}>{interrupted && <AbandonedDestination pending={pending} />}</Suspense>
      <div style={{ position: "absolute", bottom: 0, right: 0 }} aria-hidden="true">
        {SCENE_REGIONS.map((region) => <div key={region} data-parking-witness={region} style={{ width: 20 + width, height: 2 }} />)}
      </div>
    </div>
  </ScenePlacementContext.Provider></RegionHostsContext.Provider>;
}
