// The call's media model (M6; design 4.7): pure functions over what the call announces, which
// tiles are visible and how large, and how each subscription is doing. One policy for DM, group
// and Space calls: only visible tiles subscribe, a short camera tile asks for `low`, the device's
// caps decide how many pictures a page holds and how many are `main`, and a screen opens on its
// own in a DM and a small group.
//
//   const selection = selectSubscriptions({
//     kind: "group", participants, streams, tiles, pinned, watchedScreen, ignoredScreens,
//     device: "desktop", page: 0, health,
//   });
//   for (const want of selection.wants) mediaRegistry.want(want.key, want.ask);
//
// The result is one ask per visible `(peer, track)`; the runtime reconciles it with the registry.

import type { AnnouncedStream, MediaTrack, StreamPeer } from "../../bridge/screenShareBridge";
import type { MediaAsk } from "../screenShare/watchController";

export interface CameraIntent { callId: string; consumed: boolean }
export interface CameraRequest {
  callId: string; ready: boolean; requested: boolean; granted: boolean;
}

export function cameraIntentStep(
  previous: CameraIntent | null, request: CameraRequest | null,
  available: boolean | null, cancelled = false,
): { intent: CameraIntent | null; start: boolean } {
  if (request === null) return { intent: null, start: false };
  const intent = previous?.callId === request.callId ? previous
    : { callId: request.callId, consumed: request.ready };
  if (cancelled) return { intent: { ...intent, consumed: true }, start: false };
  if (intent.consumed || !request.requested || !request.ready || available === null) {
    return { intent, start: false };
  }
  return { intent: { ...intent, consumed: true }, start: available && request.granted };
}

/** A full sharer may free a place: ask again after 15 s, doubling to a minute. */
export const fullRetryDelay = (previous: number | null): number =>
  previous === null ? 15_000 : Math.min(previous * 2, 60_000);

export const mediaPeerKey = (peer: StreamPeer): string => `${peer.accountId}:${peer.deviceId}`;

/** How a call's screens open: a direct call and a small group open the first one on their own. */
export type CallKind = "dm" | "group" | "space";

/** The device's tile caps (coordinator decision 2). */
export interface TileCaps {
  cameras: number;
  main: number;
  screens: number;
}

export const DESKTOP_CAPS: TileCaps = { cameras: 16, main: 2, screens: 1 };
export const PHONE_CAPS: TileCaps = { cameras: 4, main: 1, screens: 1 };

export function capsFor(device: "desktop" | "phone"): TileCaps {
  return device === "phone" ? PHONE_CAPS : DESKTOP_CAPS;
}

/** A camera tile shorter than this many CSS pixels asks for the `low` encoding. */
export const LOW_TILE_BELOW_PX = 300;

/** The ask's `maxHeight` is one of these: no hint, a small main, or the large one. */
export function clampMaxHeight(height: number): 0 | 360 | 720 {
  if (height <= 0 || height < LOW_TILE_BELOW_PX) return 0;
  return height < 400 ? 360 : 720;
}

/** One visible tile, as the stage measured it. */
export interface VisibleTile {
  peer: StreamPeer;
  track: MediaTrack;
  /** The tile's height in CSS pixels, `0` before the first measurement. */
  height: number;
}

/** A screen this device watches, with the generation it was opened on. */
export interface WatchedScreen {
  peer: StreamPeer;
  generation: string;
}

export interface SelectSubscriptionsInput {
  kind: CallKind;
  self?: StreamPeer;
  participants: readonly StreamPeer[];
  streams: readonly AnnouncedStream[];
  /** The tiles the stage shows now, with their measured heights. */
  tiles: readonly VisibleTile[];
  /** The pinned camera's key (`mediaKey`), when one is pinned. */
  pinned: string | null;
  /** The screen this device watches now, if any. */
  watchedScreen: WatchedScreen | null;
  /** Screen generations the viewer stopped watching: they do not open on their own again. */
  ignoredScreens: readonly string[];
  device: "desktop" | "phone";
  /** The camera page this device shows. */
  page: number;
  /** The media key of every entry that lowered itself: a camera to `low`, a screen to T0. */
  health: ReadonlyMap<string, boolean>;
}

export interface SubscriptionWant {
  key: string;
  peer: StreamPeer;
  track: MediaTrack;
  ask: MediaAsk;
  /** The tile's measured height, for the stage's own sizing. */
  height: number;
  /** Whether this ask is a `main` camera picture. */
  main: boolean;
}

export interface SelectionResult {
  wants: SubscriptionWant[];
  page: number;
  pages: number;
  /** The screen this device watches after the decision. */
  screen: WatchedScreen | null;
  /** The first screen opened without a click, for the runtime's own bookkeeping. */
  autoScreen: boolean;
  mainCount: number;
}

/** The screen's own key in the ignored set: one generation of one device. */
export function screenKey(peer: StreamPeer, generation: string): string {
  return `${mediaPeerKey(peer)}:${generation}`;
}

function cameraKey(peer: StreamPeer): string {
  return `${mediaPeerKey(peer)}:camera`;
}

function samePeer(left: StreamPeer, right: StreamPeer): boolean {
  return left.accountId === right.accountId && left.deviceId === right.deviceId;
}

/** Whether an announced screen may open without a click: a DM or a group of at most 4. */
export function autoWatchAllowed(kind: CallKind, participantCount: number): boolean {
  return kind === "dm" || (kind === "group" && participantCount <= 4);
}

/** A camera's ask for its tile: `low` below 300 px or when it is not one of the `main` ones. */
export function cameraAsk(height: number, lowered: boolean, main: boolean): MediaAsk {
  const useMain = main && !lowered && height >= LOW_TILE_BELOW_PX;
  return {
    encoding: useMain ? 0 : 1,
    maxTemporal: lowered ? 0 : 1,
    maxHeight: useMain ? clampMaxHeight(height) : 0,
  };
}

/** A screen's ask: main, or T0 only when the viewer lowered itself. */
export function screenAsk(lowered: boolean): MediaAsk {
  return { encoding: 0, maxTemporal: lowered ? 0 : 1, maxHeight: 720 };
}

/**
 * The ask for every visible `(peer, track)`, with the camera page and the screen this device
 * watches (design 4.7). The input is plain facts, so the policy is testable without a store.
 */
export function selectSubscriptions(input: SelectSubscriptionsInput): SelectionResult {
  const caps = capsFor(input.device);
  const allowed = new Set(input.participants.map(mediaPeerKey));
  const cameras = new Map<string, AnnouncedStream>();
  const screens: AnnouncedStream[] = [];
  for (const stream of input.streams) {
    const key = mediaPeerKey(stream.sharer);
    if (!allowed.has(key)) continue;
    if (stream.track === "camera") {
      if (!cameras.has(key)) cameras.set(key, stream);
    } else if (stream.track === "screen") {
      screens.push(stream);
    }
  }

  // Only visible camera tiles subscribe; a hidden tile is not in `tiles`.
  const visible = new Map<string, VisibleTile>();
  for (const tile of input.tiles) {
    if (tile.track !== "camera") continue;
    const key = mediaPeerKey(tile.peer);
    if (!allowed.has(key) || !cameras.has(key)) continue;
    visible.set(key, tile);
  }
  const candidates = [...visible.values()].sort((left, right) =>
    mediaPeerKey(left.peer).localeCompare(mediaPeerKey(right.peer)));
  // Each viewer pages from just after itself, so a full call spreads its asks over every sharer.
  const own = input.self ? mediaPeerKey(input.self) : "";
  const start = Math.max(0, candidates.findIndex((tile) =>
    mediaPeerKey(tile.peer).localeCompare(own) > 0));
  const ordered = [...candidates.slice(start), ...candidates.slice(0, start)];
  const pages = Math.max(1, Math.ceil(ordered.length / caps.cameras));
  const page = Math.max(0, Math.min(Math.trunc(input.page), pages - 1));
  const pageTiles = ordered.slice(page * caps.cameras, (page + 1) * caps.cameras);

  // A pinned picture is one of the `main` ones; the rest go largest first.
  const pinned = input.pinned;
  const mainOrder = [...pageTiles].sort((left, right) => {
    const leftPinned = pinned !== null && cameraKey(left.peer) === pinned;
    const rightPinned = pinned !== null && cameraKey(right.peer) === pinned;
    if (leftPinned !== rightPinned) return leftPinned ? -1 : 1;
    return right.height - left.height;
  });
  const mainSet = new Set(
    mainOrder
      .filter((tile) => tile.height >= LOW_TILE_BELOW_PX && !input.health.get(cameraKey(tile.peer)))
      .slice(0, caps.main)
      .map((tile) => mediaPeerKey(tile.peer)),
  );

  const wants: SubscriptionWant[] = pageTiles.map((tile) => {
    const key = cameraKey(tile.peer);
    const main = mainSet.has(mediaPeerKey(tile.peer));
    return {
      key,
      peer: tile.peer,
      track: "camera" as const,
      ask: cameraAsk(tile.height, input.health.get(key) === true, main),
      height: tile.height,
      main,
    };
  });

  // One watched screen per device. A watched one is kept while it is live; otherwise the first
  // one opens in a DM or a small group, unless this device stopped that very share.
  const ignored = new Set(input.ignoredScreens);
  const liveScreen = (screen: WatchedScreen | null): AnnouncedStream | null => {
    if (screen === null) return null;
    return screens.find((stream) => samePeer(stream.sharer, screen.peer) &&
      stream.info.generation === screen.generation) ?? null;
  };
  let watched = liveScreen(input.watchedScreen);
  let autoScreen = false;
  if (watched === null && autoWatchAllowed(input.kind, input.participants.length)) {
    const first = screens.find((stream) => !ignored.has(screenKey(stream.sharer, stream.info.generation)));
    if (first !== undefined) {
      watched = first;
      autoScreen = true;
    }
  }
  const screen = watched === null
    ? null : { peer: watched.sharer, generation: watched.info.generation };
  if (watched !== null && caps.screens > 0) {
    wants.push({
      key: `${mediaPeerKey(watched.sharer)}:screen`,
      peer: watched.sharer,
      track: "screen",
      ask: screenAsk(input.health.get(`${mediaPeerKey(watched.sharer)}:screen`) === true),
      height: 0,
      main: true,
    });
  }

  return {
    wants,
    page,
    pages,
    screen,
    autoScreen,
    mainCount: mainSet.size,
  };
}

/** One subscription's health step: troubled for 2 s lowers it; healthy for 10 s brings it back. */
export interface HealthState {
  lowered: boolean;
  troubledSince: number | null;
  healthySince: number | null;
}

export const LOWER_AFTER_MS = 2_000;
export const CLIMB_AFTER_MS = 10_000;

export function initialHealth(): HealthState {
  return { lowered: false, troubledSince: null, healthySince: null };
}

/**
 * `troubled` is skipped or late frames in this moment; `at` is a clock in milliseconds. A viewer
 * in trouble lowers itself first: a `main` camera to `low`, a screen to T0. It climbs back after
 * ten healthy seconds.
 */
export function healthStep(state: HealthState, troubled: boolean, at: number): HealthState {
  if (!state.lowered) {
    if (!troubled) return state.troubledSince === null ? state : { ...state, troubledSince: null };
    const since = state.troubledSince ?? at;
    return at - since >= LOWER_AFTER_MS
      ? { lowered: true, troubledSince: null, healthySince: at }
      : { ...state, troubledSince: since };
  }
  if (troubled) return { ...state, healthySince: null };
  const since = state.healthySince ?? at;
  return at - since >= CLIMB_AFTER_MS
    ? { lowered: false, troubledSince: null, healthySince: null }
    : { ...state, healthySince: since };
}

/** A session's lifetime facts and consent, as each call binding supplies them. */
export interface CallMediaSession {
  key: string;
  /** One consent request survives lock/reconnect attachment changes. */
  requestKey: string;
  ready: boolean;
  cancelled: boolean;
  mayShare: boolean;
  granted: boolean;
  requested: boolean;
  available: boolean | null;
  streams: readonly AnnouncedStream[];
  kind: CallKind;
  /** This device, where the call knows it: its camera pages start after it. */
  self?: StreamPeer;
  participants: readonly StreamPeer[];
  current(): boolean;
}

/** A one-to-one call keeps the camera's large shape: a DM, or a two-person group. */
export function isOneToOne(session: Pick<CallMediaSession, "kind" | "participants">): boolean {
  return session.kind === "dm" ||
    (session.kind === "group" && session.participants.length === 2);
}

/** What the stage reads of the runtime: the page, the focus, and whether this host shows it. */
export interface CallMediaSnapshot {
  /** This host is the call's one picture host. */
  primary: boolean;
  page: number;
  pages: number;
  /** The media keys of the camera tiles on the page the viewer watches. */
  cameras: readonly string[];
  /** The pinned camera's media key, or the watched screen won. */
  pinned: string | null;
  /** The media key of the screen this device watches, `null` in none. */
  watchedScreen: string | null;
  kind: CallKind;
}
