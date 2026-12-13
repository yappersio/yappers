import type { RegionHosts, ScenePlacement } from "../../app/shell/RegionSlots";
import { captureHostState, moveHost, restoreHostState, type HostState } from "../../app/shell/hostMove";
import { syncAnatomy } from "../../shared/ui/anatomy";
import { layerStack } from "../../shared/ui/overlay/layerStack";

export const SCENE_REGIONS = ["navHeader", "nav", "stageHeader", "stage", "context"] as const;
export type SceneRegion = (typeof SCENE_REGIONS)[number];
export type SceneHosts = Record<SceneRegion, HTMLElement>;
export interface SceneRegionTarget { parent: HTMLElement; bounds: HTMLElement }
export type SceneTargets = Partial<Record<SceneRegion, SceneRegionTarget>>;

/** Slots take no box. Measure their actual regional ancestors, never the slot or another region. */
export function sceneTargets(shell: RegionHosts, placement: ScenePlacement): SceneTargets {
  const result: SceneTargets = {};
  const add = (region: SceneRegion, parent: HTMLElement | null, bounds: HTMLElement | null) => {
    if (parent?.isConnected && bounds?.isConnected) result[region] = { parent, bounds };
  };
  add("navHeader", shell.navHeader, placement.navHeader.current);
  add("nav", shell.nav, placement.nav.current);
  add("stage", placement.stage.current, placement.stage.current);
  add("stageHeader", shell.stageHeader, shell.stageHeader.closest<HTMLElement>(
    '.hub-scope-shell.hub-part-stage-header',
  ));
  add("context", shell.context, shell.context.closest<HTMLElement>(
    '.hub-scope-shell.hub-part-context-content',
  ));
  return result;
}

export interface SceneParkingEnvironment {
  create(): HTMLElement;
  capture(host: HTMLElement): HostState;
  move(parent: HTMLElement, host: HTMLElement): void;
  restore(state: HostState): void;
  canRestoreFocus(host: HTMLElement): boolean;
}

const browserEnvironment: SceneParkingEnvironment = {
  create: () => document.createElement("div"),
  capture: captureHostState,
  move: moveHost,
  restore: restoreHostState,
  canRestoreFocus(host) {
    if (layerStack.modalDepth() !== 0 || host.closest("[inert], [hidden], [aria-hidden='true']") !== null) return false;
    const doc = host.ownerDocument;
    const focused = doc.activeElement;
    return focused === null || focused === doc.body || focused === doc.documentElement || host.contains(focused);
  },
};

export interface SceneParking {
  hosts: SceneHosts;
  frames: SceneHosts;
  connect(targets: SceneTargets, fallback: HTMLElement): void;
  reconcile(targets: SceneTargets): void;
  measure(region: SceneRegion, source: HTMLElement, width: number, height: number): void;
  remember(region: SceneRegion): void;
  adopt(region: SceneRegion, parent: HTMLElement): () => void;
  disconnect(): void;
}

/** Detached allocation only; an abandoned render never connects anything to the document. */
export function createSceneParking(identity: string, env = browserEnvironment): SceneParking {
  const make = (part: string, region: SceneRegion) => {
    const element = env.create();
    element.dataset.scope = "space-scene";
    element.dataset.part = part;
    element.dataset.region = region;
    element.dataset.scene = identity;
    syncAnatomy(element);
    return element;
  };
  const hosts = Object.fromEntries(SCENE_REGIONS.map((region) => [region, make("host", region)])) as SceneHosts;
  const frames = Object.fromEntries(SCENE_REGIONS.map((region) => {
    const frame = make("parked-frame", region);
    frame.inert = true;
    frame.setAttribute("aria-hidden", "true");
    frame.dataset.bounds = "cold";
    frame.style.width = "0px";
    frame.style.height = "0px";
    return [region, frame];
  })) as SceneHosts;
  const saved = new Map<SceneRegion, HostState>();
  const adoptionLeases = new Map<SceneRegion, number>();
  const adoptions = new Map<SceneRegion, { parent: HTMLElement; generation: number; lease: number }>();
  let targets: SceneTargets = {};
  let fallback: HTMLElement | null = null;
  let connected = false;
  let generation = 0;

  function currentAdoption(region: SceneRegion) {
    const adoption = adoptions.get(region);
    return connected && adoption?.generation === generation && adoptionLeases.get(region) === adoption.lease
      ? adoption : undefined;
  }

  function park(region: SceneRegion) {
    const host = hosts[region];
    const frame = frames[region];
    if (host.parentElement === frame) return;
    // A physical shell removal can precede ref cleanup. Use the last clean event snapshot then.
    if (host.isConnected) saved.set(region, env.capture(host));
    env.move(frame, host);
  }

  function adoptCurrent(region: SceneRegion) {
    const adoption = currentAdoption(region);
    const host = hosts[region];
    if (adoption === undefined || !adoption.parent.isConnected) { park(region); return; }
    if (host.parentElement === adoption.parent) return;
    env.move(adoption.parent, host);
    const state = saved.get(region);
    if (state !== undefined) env.restore({ ...state, focus: env.canRestoreFocus(host) ? state.focus : null });
  }

  function reconcile(next: SceneTargets) {
    if (!connected || fallback === null) return;
    for (const region of SCENE_REGIONS) {
      const frame = frames[region];
      const target = next[region];
      if (targets[region]?.bounds !== target?.bounds) {
        // An unavailable/new target is cold until its own clean observer delivery.
        frame.dataset.bounds = "cold";
        frame.style.width = "0px";
        frame.style.height = "0px";
      }
      const parent = target?.parent ?? fallback;
      if (parent.isConnected && frame.parentElement !== parent) env.move(parent, frame);
      // A non-null old Adopt parent can be disconnected when an overlay closes.
      // Keep the host connected; only a still-live logical ref lease may re-adopt it on reconnection.
      adoptCurrent(region);
    }
    targets = next;
  }

  return {
    hosts, frames,
    connect(next, holder) {
      generation += 1;
      connected = true;
      fallback = holder;
      reconcile(next);
    },
    reconcile,
    measure(region, source, width, height) {
      if (!connected || targets[region]?.bounds !== source) return;
      const frame = frames[region];
      const valid = Number.isFinite(width) && Number.isFinite(height) && width > 0 && height > 0;
      const w = `${valid ? width : 0}px`, h = `${valid ? height : 0}px`;
      if (frame.style.width === w && frame.style.height === h) return;
      frame.dataset.bounds = valid ? "warm" : "cold";
      frame.style.width = w;
      frame.style.height = h;
    },
    remember(region) {
      const adoption = currentAdoption(region);
      const host = hosts[region];
      if (adoption?.parent.isConnected && host.isConnected && host.parentElement === adoption.parent) {
        saved.set(region, env.capture(host));
      }
    },
    adopt(region, parent) {
      if (!connected) return () => undefined;
      const mine = generation;
      const lease = (adoptionLeases.get(region) ?? 0) + 1;
      adoptionLeases.set(region, lease);
      adoptions.set(region, { parent, generation: mine, lease });
      adoptCurrent(region);
      return () => {
        // Ref cleanup from an older placeholder cannot steal an already re-adopted host.
        if (!connected || mine !== generation || adoptionLeases.get(region) !== lease ||
          currentAdoption(region)?.parent !== parent) return;
        // Logical Activity cleanup cancels the desire even if the physical parent already disappeared.
        adoptions.delete(region);
        park(region);
      };
    },
    disconnect() {
      connected = false;
      generation += 1;
      adoptions.clear();
      for (const region of SCENE_REGIONS) {
        // StrictMode may reconnect this exact group; retain recorded scroll, never restore focus on disposal.
        if (hosts[region].isConnected && hosts[region].parentElement !== frames[region]) {
          saved.set(region, env.capture(hosts[region]));
        }
        hosts[region].remove();
        frames[region].remove();
      }
      targets = {};
      fallback = null;
    },
  };
}
