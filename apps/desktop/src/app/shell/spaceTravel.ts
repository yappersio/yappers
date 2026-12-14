// Space and peer travel (design-system 5.3, 5.3.7, 8.3) over P1D's two-phase
// portal engine. The shell builds the request -- where the user is now and
// where they go, with only the facts the backend reported -- and the engine
// owns the sequence: prepare, cover, the one sanctioned `navigate()` at
// `coverAt`, arrival, reveal, settle. A keyboard-initiated travel moves focus
// to the destination's composer when it is writable, else to the stage
// heading, once the portal settles.
//
// Arrival: the destination route calls `useTravelArrival(key, ready)` once
// its scene is committed and laid out. Until a route claims its key, the
// shell's stage signals arrival itself when the destination path commits,
// so no travel waits out the engine's 700 ms limit for a route that does not
// report yet. A destination already on screen plays no portal: another
// channel of the current Space is a plain route change (M3), the open
// channel or conversation is nothing at all.
//
// The click frame belongs to the portal: the shell's own updates that
// re-render React (the destination's prefetch, the travel status that
// status lines read) wait until the portal's first frame has been painted
// (`afterFirstFrame`).

import { useCallback, useLayoutEffect, useRef } from "react";
import { matchPath, useLocation, useNavigate } from "react-router";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { fetchScopedSpaceChannels } from "../../features/scopedSpaces/scopedSpaceQueries";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
  scopedMembersKey,
} from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { landingChannel } from "../../features/scopedSpaces/spaceLanding";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import type { PortalFacts, PortalKind, PortalRequest } from "../../shared/theme/themePack";
import { spaceCodes } from "../../shared/ui/art/spaceCode";
import { portalEngine } from "../../shared/ui/portal/portalEngine";
import { usePortalArrival } from "../../shared/ui/portal/usePortalArrival";
import {
  HOME_PLACE_KEY,
  placeForLook,
  spaceArtStore,
  type PlaceRef,
} from "../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { uiSound } from "../sounds/uiSounds";
import {
  buildConversationRoute,
  buildSpaceChannelRoute,
  buildSpaceRoute,
  parseBackedProductRoute,
  productLocationState,
  productRoutePaths,
} from "../router/routeDescriptors";
import { spaceTravelSound } from "./spaceTravelSound";
import { playMobileSpaceSwitch } from "../../mobile/mobileSpaceSwitch";

export interface SpaceTravelTarget {
  spaceId: string;
  channelId?: string;
  /** The activated item's rectangle. */
  origin?: DOMRect;
  /** Keyboard-initiated: focus moves into the destination after arrival (8.3). */
  keyboard?: boolean;
  /** A keyboard shortcut (Ctrl+1 to 9, Ctrl+Alt+Up and Down): the quick portal (5.3.6). */
  quick?: boolean;
}

export interface PeerTravelTarget {
  peerAccountId: string;
  origin?: DOMRect;
  keyboard?: boolean;
}

export function spaceArrivalKey(spaceId: string): string {
  return `space:${spaceId}`;
}

export function peerArrivalKey(peerAccountId: string): string {
  return `peer:${peerAccountId}`;
}

/** The device-local place of a Space, or its default scene (outside React). */
export function placeOfSpace(spaceId: string): PlaceRef {
  return placeForLook(spaceArtStore.getState().entries[spaceId]??null,spaceId,appliedAppearanceStore.getState().effective.look);
}

export function homePlace(): PlaceRef {
  return placeForLook(spaceArtStore.getState().entries[HOME_PLACE_KEY]??null,HOME_PLACE_KEY,appliedAppearanceStore.getState().effective.look,true);
}

/** The Space a pathname shows, if any. */
export function spaceIdOfPath(pathname: string): string | null {
  const match =
    matchPath(`${productRoutePaths.spaces}/:spaceId/*`, pathname) ?? matchPath(`${productRoutePaths.spaces}/:spaceId`, pathname);
  const id = match?.params.spaceId;
  return id === undefined ? null : decodeURIComponent(id);
}

function cachedSpaces(): readonly ScopedSpaceSummary[] {
  const entry = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
  return entry?.kind === "spaceList" ? entry.spaces : [];
}

function reportedFacts(space: ScopedSpaceSummary): PortalFacts {
  const members = scopedSpaceQueryStore.getState().entries[scopedMembersKey(space.spaceId)];
  return {
    channels: space.channelCount,
    ...(members?.kind === "members" && members.status !== "loading" ? { members: members.members.length } : {}),
  };
}

function currentAccountId(): string | null {
  const load = canonicalStore.getState().loadState;
  return load.kind === "ready" && load.snapshot.account.state === "ready" ? load.snapshot.account.accountId : null;
}

// ---------------------------------------------------------------------------
// Arrival.

interface PendingArrival {
  key: string;
  path: string;
}

let pendingArrival: PendingArrival | null = null;
const claimedArrivals = new Map<string, number>();

/** How long `afterFirstFrame` waits for a frame at most (a hidden window paints none), in ms. */
const FIRST_FRAME_LIMIT_MS = 100;

/**
 * Runs `task` once the next frame has been painted (a task after that frame's
 * callbacks), or after `FIRST_FRAME_LIMIT_MS` when no frame comes.
 */
export function afterFirstFrame(task: () => void): void {
  let ran = false;
  const run = () => {
    if (ran) return;
    ran = true;
    task();
  };
  requestAnimationFrame(() => setTimeout(run, 0));
  setTimeout(run, FIRST_FRAME_LIMIT_MS);
}

/** A Space travel on its way, for status lines ("Jumping // TCR -> IST"): codes, else names. */
export interface TravelStatus {
  arrivalKey: string;
  from: string;
  to: string;
}

/** The Space travel playing now, set after its first frame and cleared when it settles. */
export const travelStatusStore = createStore<{ travel: TravelStatus | null }>()(() => ({ travel: null }));

/** Plays a travel and drops its pending arrival once it settles or is superseded. */
function playTravel(req: PortalRequest, keyboard: boolean): void {
  const space = req.kind === "space" || req.kind === "space-quick";
  let done = false;
  if (space) {
    afterFirstFrame(() => {
      if (done) return;
      travelStatusStore.setState({
        travel: {
          arrivalKey: req.arrivalKey,
          from: req.from.code ?? req.from.label,
          to: req.to.code ?? req.to.label,
        },
      });
    });
  }
  const settle = () => {
    done = true;
    if (pendingArrival?.key === req.arrivalKey) pendingArrival = null;
    if (travelStatusStore.getState().travel?.arrivalKey === req.arrivalKey) {
      travelStatusStore.setState({ travel: null });
    }
  };
  void portalEngine.travel(req).then(
    () => {
      settle();
      if (keyboard) focusStageArrival(document, true);
    },
    settle,
  );
}

/**
 * The destination's arrival signal: call it from the route a travel lands on,
 * with `ready` once the scene is committed and laid out. Claiming the key
 * stands the shell's own fallback down for it.
 */
export function useTravelArrival(arrivalKey: string | null, ready: boolean): void {
  useLayoutEffect(() => {
    if (arrivalKey === null) return undefined;
    claimedArrivals.set(arrivalKey, (claimedArrivals.get(arrivalKey) ?? 0) + 1);
    return () => {
      const count = (claimedArrivals.get(arrivalKey) ?? 1) - 1;
      if (count <= 0) claimedArrivals.delete(arrivalKey);
      else claimedArrivals.set(arrivalKey, count);
    };
  }, [arrivalKey]);
  usePortalArrival(arrivalKey, ready);
}

/**
 * The shell's fallback: once the destination path has committed and no route
 * claims the key, the stage signals arrival. Runs in the stage's layout
 * effect, after the routes' own.
 */
export function useShellArrivalFallback(pathname: string): void {
  useLayoutEffect(() => {
    const pending = pendingArrival;
    if (pending === null || !pathname.startsWith(pending.path)) return;
    pendingArrival = null;
    if (!claimedArrivals.has(pending.key)) portalEngine.arrive(pending.key);
  }, [pathname]);
}

// ---------------------------------------------------------------------------
// Focus after a keyboard-initiated travel (8.3).

const WRITABLE_COMPOSER = '[data-region="stage"] textarea:not([readonly]):not([disabled])';
const STAGE_HEADING = '[data-region="stage"] h1, [data-region="stage"] [data-stage-heading]';

/**
 * Whether an element can take focus where the user sees it: not inside an
 * inert, hidden or closed-dialog subtree (a prepared scene, a closed edit
 * dialog), and laid out.
 */
function shown(element: HTMLElement): boolean {
  return element.closest("[inert], [hidden], dialog:not([open])") === null && element.getClientRects().length > 0;
}

/**
 * Moves focus into the stage after a keyboard-initiated route change or
 * travel: the writable composer when asked for, else the stage heading,
 * else the stage itself -- the first candidate that is shown and actually
 * takes focus.
 */
export function focusStageArrival(doc: Document, preferComposer: boolean): void {
  const composers = preferComposer ? [...doc.querySelectorAll<HTMLElement>(WRITABLE_COMPOSER)] : [];
  const headings = [...doc.querySelectorAll<HTMLElement>(STAGE_HEADING)];
  const stage = doc.querySelector<HTMLElement>('[data-region="stage"]');
  const candidates = [...composers.filter(shown), ...headings.filter(shown), ...(stage === null ? [] : [stage])];
  for (const target of candidates) {
    if (target.tabIndex < 0 && !target.hasAttribute("tabindex")) target.tabIndex = -1;
    target.focus({ preventScroll: true });
    if (doc.activeElement === target) return;
  }
}

// ---------------------------------------------------------------------------
// Requests.

interface Origin {
  place: PlaceRef;
  label: string;
  code?: string;
  facts?: PortalFacts;
}

function useOrigin(): () => Origin {
  const location = useLocation();
  const { messages } = useI18n();
  const latest = useRef({ pathname: location.pathname, routes: messages.shell.routes });
  latest.current = { pathname: location.pathname, routes: messages.shell.routes };
  return useCallback(() => {
    const { pathname, routes } = latest.current;
    const spaceId = spaceIdOfPath(pathname);
    if (spaceId !== null) {
      const spaces = cachedSpaces();
      const space = spaces.find((candidate) => candidate.spaceId === spaceId);
      if (space !== undefined) {
        return {
          place: placeOfSpace(spaceId),
          label: space.name,
          code: spaceCodes(spaces.map((item) => ({ id: item.spaceId, name: item.name }))).get(spaceId),
          facts: reportedFacts(space),
        };
      }
    }
    const route = parseBackedProductRoute(pathname)?.kind ?? "home";
    return { place: homePlace(), label: routes[route] };
  }, []);
}

/**
 * Builds the travel request to a Space from where the user is now, or null
 * when the Space is unknown or already on screen (the current Space's
 * channels are reached without a portal). Shared by travel and prepare so a
 * prepared portal matches the one that plays.
 */
export function useSpaceTravelRequest(): (target: SpaceTravelTarget, kind: PortalKind) => PortalRequest | null {
  const navigate = useNavigate();
  const location = useLocation();
  const origin = useOrigin();
  const pathname = useRef(location.pathname);
  pathname.current = location.pathname;
  const navigateRef = useRef(navigate);
  navigateRef.current = navigate;
  return useCallback(
    (target, kind) => {
      const accountId = currentAccountId();
      if (accountId === null) return null;
      const spaces = cachedSpaces();
      const space = spaces.find((candidate) => candidate.spaceId === target.spaceId);
      if (space === undefined) return null;
      if (spaceIdOfPath(pathname.current) === target.spaceId) return null;
      const codes = spaceCodes(spaces.map((item) => ({ id: item.spaceId, name: item.name })));
      const arrivalKey = spaceArrivalKey(target.spaceId);
      return {
        kind,
        from: { ...origin(), origin: target.origin },
        to: { place: placeOfSpace(target.spaceId), label: space.name, code: codes.get(target.spaceId), facts: reportedFacts(space) },
        arrivalKey,
        navigate: () => {
          // The portal cover may have fetched the landing channel since
          // preparation. Go there in one commit, without a second route
          // render and channel-list refresh from the bare Space redirect.
          const state = scopedSpaceQueryStore.getState();
          const cached = state.accountId === accountId ? state.entries[scopedChannelsKey(target.spaceId)] : null;
          const channelId = target.channelId ?? (cached?.kind === "channels" && cached.status === "ready"
            ? landingChannel(target.spaceId, cached.channels) : null);
          const route = channelId === null
            ? buildSpaceRoute(target.spaceId) : buildSpaceChannelRoute(target.spaceId, channelId);
          pendingArrival = { key: arrivalKey, path: buildSpaceRoute(target.spaceId) };
          void navigateRef.current(route, { state: productLocationState(accountId) });
        },
      };
    },
    [origin],
  );
}

/** Fetches what a Space's scene first needs, unless it is already cached. */
export function prefetchSpace(spaceId: string): void {
  if (scopedSpaceQueryStore.getState().entries[scopedChannelsKey(spaceId)] !== undefined) return;
  void fetchScopedSpaceChannels(scopedSpaceQueryStore, spaceId);
}

/**
 * Travels to a Space with the active experience's portal (design-system
 * 5.3). Inside the Space on screen, a channel is a plain route change and
 * the open channel is left as it is.
 */
export function useSpaceTravel(): (target: SpaceTravelTarget) => void {
  const build = useSpaceTravelRequest();
  const navigate = useNavigate();
  const location = useLocation();
  const latest = useRef({ navigate, pathname: location.pathname });
  latest.current = { navigate, pathname: location.pathname };
  return useCallback(
    (target) => {
      const { navigate: go, pathname } = latest.current;
      if (isMobileRuntime()) {
        const accountId = currentAccountId();
        if (accountId === null) return;
        // The phone goes straight to the channel the Space opens on when its list is known, so
        // the Space's own route (tabs, an empty stage) never paints in between.
        const entry = scopedSpaceQueryStore.getState().entries[scopedChannelsKey(target.spaceId)];
        const channelId = target.channelId
          ?? (entry?.kind === "channels" ? landingChannel(target.spaceId, entry.channels) : null);
        const route = channelId === null
          ? buildSpaceRoute(target.spaceId) : buildSpaceChannelRoute(target.spaceId, channelId);
        const arrive = () => void go(route, { state: productLocationState(accountId) });
        // The look's switch plays only when the landing channel is known, so it never covers a
        // Space's own route; then the travel sound plays with it.
        const space = cachedSpaces().find((candidate) => candidate.spaceId === target.spaceId);
        const switched = channelId !== null && space !== undefined && spaceIdOfPath(pathname) !== target.spaceId &&
          playMobileSpaceSwitch({ label: space.name },
            target.origin ?? null, route, arrive);
        if (switched) uiSound(spaceTravelSound(cachedSpaces(), spaceIdOfPath(pathname), target.spaceId));
        else arrive();
        return;
      }
      if (spaceIdOfPath(pathname) === target.spaceId) {
        const accountId = currentAccountId();
        if (target.channelId === undefined || accountId === null) return;
        const route = buildSpaceChannelRoute(target.spaceId, target.channelId);
        if (route === pathname) return;
        // A keyboard choice moves focus to the channel's composer once the
        // route change has committed (8.3).
        void Promise.resolve(go(route, { state: productLocationState(accountId) })).then(() => {
          if (target.keyboard === true) focusStageArrival(document, true);
        });
        return;
      }
      const req = build(target, target.quick === true ? "space-quick" : "space");
      if (req === null) return;
      uiSound(spaceTravelSound(cachedSpaces(), spaceIdOfPath(pathname), target.spaceId));
      playTravel(req, target.keyboard === true);
      afterFirstFrame(() => prefetchSpace(target.spaceId));
    },
    [build],
  );
}

/**
 * Opens a conversation with the peer portal (design-system 5.3.7): an open
 * Explicit Workspace handoffs use their own action; this opens the inbox.
 */
export function usePeerTravel(): (target: PeerTravelTarget) => void {
  const navigate = useNavigate();
  const navigateRef = useRef(navigate);
  navigateRef.current = navigate;
  const location = useLocation();
  const latestPath = useRef(location.pathname);
  latestPath.current = location.pathname;
  const origin = useOrigin();
  const peerName = usePeerName();
  return useCallback(
    (target) => {
      const accountId = currentAccountId();
      if (accountId === null) return;
      if (isMobileRuntime()) {
        void navigateRef.current(buildConversationRoute(target.peerAccountId), { state: productLocationState(accountId) });
        return;
      }
      const route = buildConversationRoute(target.peerAccountId);
      // The conversation is already on screen: nothing to travel to.
      if (latestPath.current === route) return;
      const arrivalKey = peerArrivalKey(target.peerAccountId);
      const from = origin();
      const req: PortalRequest = {
        kind: "peer",
        from: { ...from, origin: target.origin },
        to: { place: from.place, label: peerName(target.peerAccountId) },
        arrivalKey,
        navigate: () => {
          pendingArrival = { key: arrivalKey, path: route };
          void navigateRef.current(route, { state: productLocationState(accountId) });
        },
      };
      uiSound("travelForward");
      playTravel(req, target.keyboard === true);
    },
    [origin, peerName],
  );
}

function usePeerName(): (peerAccountId: string) => string {
  const contacts = useStore(canonicalStore, (state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : null,
  );
  const latest = useRef(contacts);
  latest.current = contacts;
  return useCallback((peerAccountId) => {
    const contact = latest.current?.find((candidate) => candidate.accountId === peerAccountId);
    return contact?.profile?.displayName ?? shortId(peerAccountId);
  }, []);
}
