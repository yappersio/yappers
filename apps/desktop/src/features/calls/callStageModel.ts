// The call stage's tiles (M6; design 4.12): a pure model from the call's people, the streams they
// announce and the registry's per-subscription state to the tiles a stage draws and how they are
// arranged. Every state of the design's table comes from here; the components only render it.
//
//   const tiles = callStageTiles(input);
//   const layout = callStageLayout({ ...input, tiles });
//   layout.focused                         // the watched screen or the pinned tile
//   layout.grid / layout.strip             // the same tiles, arranged
//
// Layouts: **grid** when nothing is pinned, **focus** when a tile is pinned (the watched screen is
// enlarged on Watch, its own live tile otherwise), and **one-to-one** on a phone with two people
// (except a voice-only strip over the chat, which keeps the two small squares side by side).
// A screen opens on its own, so its tile is the picture; a second live screen is a Switch card.
// A camera that is off keeps its avatar tile, so cameras stay visible while a screen is watched.
//
// The grid's column count comes from `callGridFit`: tiles keep a 16:9 box and the count that
// gives them the largest size for the box wins (never a portrait strip).

import type { AnnouncedStream, MediaTrack, StreamPeer, StreamInfo } from "../../bridge/screenShareBridge";
import { mediaPeerKey } from "./callMediaModel";

export type CallTileState =
  | "camera-off"
  | "connecting"
  | "live"
  | "paused"
  | "full"
  | "reconnecting"
  | "cannot-play"
  | "screen-not-watched"
  | "screen-watched"
  | "own-camera"
  | "own-screen";

export type CallTileKind = "camera" | "screen";

export interface StagePerson {
  /** `scopedVoiceDeviceKey`: one tile per participant device. */
  key: string;
  accountId: string;
  deviceId: string;
  name: string;
  isLocal: boolean;
  muted: boolean;
  deafened: boolean;
}

/** The parts of a registry entry the tile model reads. */
export interface StageMedia {
  key: string;
  track: MediaTrack;
  phase: "idle" | "starting" | "watching";
  info: StreamInfo | null;
  playing: boolean;
  size?: { width: number; height: number } | null;
  notice: "reconnecting" | "catching_up" | null;
  video: boolean;
  ended: { reason: string; seq: number } | null;
  session: number;
  canvasVersion: number;
}

/** Which way a camera picture stands: a phone's upright camera is portrait. */
export type CameraOrientation = "portrait" | "landscape";

export function orientationOf(
  size: { width: number; height: number } | null | undefined,
): CameraOrientation | null {
  if (size === null || size === undefined || size.width <= 0 || size.height <= 0) return null;
  return size.height > size.width ? "portrait" : "landscape";
}

export interface CallTile {
  /** Stable across layouts: a media key, or `self:camera` / `self:screen`. */
  id: string;
  kind: CallTileKind;
  /** The registry key whose canvas this tile shows; `null` for an avatar or the own preview. */
  key: string | null;
  peer: StreamPeer | null;
  personKey: string;
  /** Whose tile it is: the seed of their avatar, as everywhere else. */
  accountId: string;
  name: string;
  /** The person whose screen it is; `false` on a camera tile. */
  screen: boolean;
  state: CallTileState;
  session: number;
  canvasVersion: number;
  pinned: boolean;
  focused: boolean;
  /** A watched screen with sound gets the stream volume control. */
  sound: boolean;
  /** A second live screen while another one is watched: its card offers Switch, not Watch. */
  alternate: boolean;
  /** The media key the runtime asks for (a screen can be not watched and have none). */
  media: string | null;
  /** A camera on another page: kept for the page count, never drawn. */
  offPage: boolean;
  /** The camera picture's orientation when known, for how it fills or fits its tile. */
  orientation?: CameraOrientation | null;
}

export interface CallStageInput {
  people: readonly StagePerson[];
  streams: readonly AnnouncedStream[];
  /** Every subscription state, by media key. */
  media: ReadonlyMap<string, StageMedia>;
  ownCamera: boolean;
  ownScreen: boolean;
  /** The media key of the watched screen, from the runtime. */
  watchedScreen: string | null;
  /** The media key of the pinned tile, from the runtime. */
  pinned: string | null;
  /** The camera media keys on the page this viewer watches; others get no tile. */
  visibleCameras: ReadonlySet<string>;
  device: "desktop" | "phone";
  page: number;
  pages: number;
  /** The call shows as the strip over its chat, not the large stage. */
  strip?: boolean;
  /** This device's camera orientation when known. */
  ownCameraOrientation?: CameraOrientation | null;
}

export interface CallStageLayout {
  mode: "grid" | "focus" | "one-to-one";
  tiles: CallTile[];
  focused: CallTile | null;
  grid: CallTile[];
  strip: CallTile[];
  /** The big and small pictures of a phone's one-to-one call. */
  big: CallTile | null;
  small: CallTile[];
}

function cameraKey(peer: StreamPeer): string {
  return `${mediaPeerKey(peer)}:camera`;
}

function screenKey(peer: StreamPeer): string {
  return `${mediaPeerKey(peer)}:screen`;
}

function samePeer(left: StreamPeer, right: StreamPeer): boolean {
  return left.accountId === right.accountId && left.deviceId === right.deviceId;
}

/** A remote camera's state, from the registry's entry. */
export function cameraTileState(media: StageMedia | undefined, announced: boolean): CallTileState {
  if (!announced) return "camera-off";
  if (media === undefined) return "connecting";
  const ended = media.ended;
  if (ended !== null) {
    switch (ended.reason) {
      case "full":
        return "full";
      case "unsupported_codec":
      case "decode_failed":
        return "cannot-play";
      case "link_lost":
        return media.notice === "reconnecting" ? "reconnecting" : "connecting";
      case "stream_ended":
      case "not_live":
      case "unavailable":
      case "blocked":
        return "camera-off";
      default:
        return "connecting";
    }
  }
  if (media.phase === "watching") {
    if (!media.video) return "paused";
    if (media.notice === "reconnecting") return "reconnecting";
    if (media.playing) return "live";
    return "connecting";
  }
  return "connecting";
}

/** A screen's state: an unwatched share is a Watch card; a watched one is the picture. */
export function screenTileState(media: StageMedia | undefined, watched: boolean): CallTileState {
  if (media === undefined) return watched ? "connecting" : "screen-not-watched";
  const ended = media.ended;
  if (ended !== null) {
    switch (ended.reason) {
      case "full":
        return "full";
      case "unsupported_codec":
      case "decode_failed":
        return "cannot-play";
      case "link_lost":
        return "reconnecting";
      default:
        return watched ? "connecting" : "screen-not-watched";
    }
  }
  if (media.phase === "idle") return watched ? "connecting" : "screen-not-watched";
  if (!watched) return "screen-not-watched";
  if (media.notice === "reconnecting") return "reconnecting";
  if (!media.video) return "paused";
  return media.playing ? "screen-watched" : "connecting";
}

/** Every tile of the call: each person's camera (or own preview), and each screen. */
export function callStageTiles(input: CallStageInput): CallTile[] {
  const tiles: CallTile[] = [];
  const screens = input.streams.filter((stream) => stream.track === "screen");
  for (const person of input.people) {
    const peer: StreamPeer = { accountId: person.accountId, deviceId: person.deviceId };
    const own = person.isLocal;
    const cameraStream = input.streams.find((stream) => stream.track === "camera" &&
      samePeer(stream.sharer, peer));
    if (own) {
      if (input.ownCamera) {
        tiles.push({
          id: "self:camera", kind: "camera", key: null, peer: null, personKey: person.key, accountId: person.accountId,
          name: person.name, screen: false, state: "own-camera", session: 0, canvasVersion: 0,
          pinned: input.pinned === "self:camera", focused: false, sound: false, alternate: false,
          media: null, offPage: false, orientation: input.ownCameraOrientation ?? null,
        });
      } else {
        tiles.push({
          id: "self:camera", kind: "camera", key: null, peer: null, personKey: person.key, accountId: person.accountId,
          name: person.name, screen: false, state: "camera-off", session: 0, canvasVersion: 0,
          pinned: false, focused: false, sound: false, alternate: false, media: null,
          offPage: false, orientation: input.ownCameraOrientation ?? null,
        });
      }
    } else {
      const key = cameraKey(peer);
      const media = input.media.get(key);
      const offPage = cameraStream !== undefined && input.visibleCameras.size > 0 &&
        !input.visibleCameras.has(key);
      const mainEncoding = cameraStream?.info.encodings[0];
      const orientation = orientationOf(media?.size ??
        (mainEncoding === undefined ? null
          : { width: mainEncoding.width, height: mainEncoding.height }));
      tiles.push({
        id: key, kind: "camera", key: cameraStream === undefined ? null : key, peer,
        personKey: person.key, accountId: person.accountId, name: person.name, screen: false,
        state: cameraTileState(media, cameraStream !== undefined),
        session: media?.session ?? 0, canvasVersion: media?.canvasVersion ?? 0,
        pinned: input.pinned === key, focused: false, sound: false, alternate: false,
        media: key, offPage, orientation,
      });
    }
    if (own && input.ownScreen) {
      tiles.push({
        id: "self:screen", kind: "screen", key: null, peer: null, personKey: person.key, accountId: person.accountId,
        name: person.name, screen: true, state: "own-screen", session: 0, canvasVersion: 0,
        pinned: false, focused: false, sound: false, alternate: false, media: null,
        offPage: false,
      });
    } else if (!own) {
      for (const stream of screens.filter((each) => samePeer(each.sharer, peer))) {
        const key = screenKey(stream.sharer);
        const media = input.media.get(key) ?? (stream.info === undefined ? undefined : undefined);
        const watched = input.watchedScreen === key;
        tiles.push({
          id: key, kind: "screen", key, peer: stream.sharer, personKey: person.key, accountId: person.accountId,
          name: person.name, screen: true, state: screenTileState(media, watched),
          session: media?.session ?? 0, canvasVersion: media?.canvasVersion ?? 0,
          pinned: false, focused: false, sound: stream.info.sound,
          alternate: !watched && input.watchedScreen !== null,
          media: key, offPage: false,
        });
      }
    }
  }
  return tiles;
}

/**
 * How many whole tiles a horizontal strip shows at once: every tile between 110 and 220 px wide,
 * so no camera is cut mid-way and a small stage still shows a readable pair. The strip scrolls by
 * whole tiles for the rest.
 */
export function stripColumnCount(width: number, gap = 12): number {
  if (width <= 0) return 3;
  const fits = Math.max(1, Math.floor((width + gap) / (110 + gap)));
  const largest = Math.max(1, Math.ceil((width + gap) / (220 + gap)));
  return Math.min(6, Math.max(largest, fits));
}

/** A tile that can hold the enlarged slot: not a card for a screen this device has not opened. */
function focusable(tile: CallTile | null, pinned: string | null): tile is CallTile {
  return tile !== null && tile.id === pinned && tile.state !== "screen-not-watched";
}

/** The layout for the tiles: grid, focus, or a phone's one-to-one picture. */
export function callStageLayout(input: CallStageInput, tiles: readonly CallTile[]): CallStageLayout {
  const drawn = tiles.filter((tile) => !tile.offPage);
  const pinned = input.pinned === null ? null
    : drawn.find((tile) => tile.id === input.pinned) ?? null;
  const focused = focusable(pinned, input.pinned) ? pinned : null;
  // A voice-only strip has no picture to give the phone's big slot: its two squares stay equal.
  const oneToOne = input.device === "phone" &&
    input.people.filter((person) => !person.isLocal).length === 1 &&
    (input.strip !== true || drawn.some(tileHasPicture));
  const screenTile = drawn.find((tile) => tile.kind === "screen") ?? null;
  const openScreen = drawn.find((tile) => tile.kind === "screen" &&
    tile.state !== "screen-not-watched") ?? null;
  if (oneToOne) {
    // A second live screen needs a strip for its Switch card; everything else keeps the phone's
    // big picture with this device's small one. A screen opens automatically, so on a phone it
    // takes the big slot even before a Watch.
    if (drawn.some((tile) => tile.kind === "screen" && tile.state === "screen-not-watched")) {
      const big = openScreen ?? focused ?? screenTile;
      if (big !== null) {
        return {
          mode: "focus", tiles: [...drawn], focused: { ...big, focused: true }, grid: [],
          strip: drawn.filter((tile) => tile.id !== big.id), big: null, small: [],
        };
      }
    }
    const remote = input.people.find((person) => !person.isLocal);
    const chosen = openScreen ?? focused ?? (remote === undefined ? null
      : drawn.find((tile) => tile.kind === "camera" && tile.personKey === remote.key) ?? null);
    const big = chosen === null ? null : { ...chosen, focused: true };
    const small = drawn.filter((tile) => tile.id !== big?.id && tile.kind === "camera");
    return {
      mode: "one-to-one", tiles: [...drawn], focused: big, grid: [], strip: [],
      big, small,
    };
  }
  if (focused !== null) {
    const strip = drawn.filter((tile) => tile.id !== focused.id);
    return {
      mode: "focus",
      tiles: [...drawn],
      focused: { ...focused, focused: true },
      grid: [],
      strip,
      big: null,
      small: [],
    };
  }
  return {
    mode: "grid",
    tiles: [...drawn],
    focused: null,
    grid: [...drawn],
    strip: [],
    big: null,
    small: [],
  };
}

/** Every camera and screen tile keeps this shape, in the grid and in the enlarged slot. */
export const CALL_TILE_ASPECT = 16 / 9;

/** A call without a picture keeps this shape: a square reads larger in the same room. */
export const CALL_AUDIO_TILE_ASPECT = 1;

/** The grid's largest column cap; past it a tile would be a strip even in a wide, short box. */
export const CALL_GRID_MAX_COLUMNS = 8;

/** The narrowest a grid tile gets: a face and a short name still read at this width. */
export const CALL_GRID_MIN_TILE_WIDTH = 96;

export interface CallGridFit {
  columns: number;
  rows: number;
  /** The whole grid is taller than the box: it scrolls, with whole tiles. */
  scroll: boolean;
}

/**
 * The grid's column count for a box: every tile keeps its shape (`aspect`: 16:9 with a picture,
 * square without one), and the smallest count whose whole grid fits the box wins, which gives the
 * largest tile. When no count fits, the smallest grid no taller than two boxes scrolls: still
 * large tiles, never a portrait strip. `width` or `height` 0 (before the first measurement) falls
 * back to 1-2-3.
 */
export function callGridFit(count: number, width: number, height: number, gap = 8,
  aspect = CALL_TILE_ASPECT): CallGridFit {
  const tileAspect = aspect > 0 ? aspect : CALL_TILE_ASPECT;
  const total = Math.max(0, Math.trunc(count));
  if (total === 0) return { columns: 1, rows: 0, scroll: false };
  if (width <= 0 || height <= 0) {
    const columns = total <= 1 ? 1 : total <= 4 ? 2 : 3;
    return { columns, rows: Math.ceil(total / columns), scroll: false };
  }
  let fitting: CallGridFit | null = null;
  let scrolling: CallGridFit | null = null;
  let last: CallGridFit | null = null;
  for (let columns = 1; columns <= Math.min(total, CALL_GRID_MAX_COLUMNS); columns += 1) {
    const tileWidth = (width - gap * (columns - 1)) / columns;
    if (tileWidth < CALL_GRID_MIN_TILE_WIDTH) continue;
    const rows = Math.ceil(total / columns);
    const block = rows * (tileWidth / tileAspect) + gap * (rows - 1);
    const candidate = { columns, rows, scroll: false };
    last = candidate;
    if (fitting === null && block <= height + 0.5) fitting = candidate;
    if (scrolling === null && block <= height * 2 + 0.5) scrolling = candidate;
  }
  const chosen = fitting ?? scrolling ?? last;
  if (chosen === null) return { columns: 1, rows: total, scroll: true };
  return { ...chosen, scroll: fitting === null };
}

export interface CallGridTileSize {
  width: number;
  height: number;
}

/**
 * The grid tile's own box in whole px for a `callGridFit` answer: the largest `aspect` box that
 * fits one column and, unless the grid scrolls, one row's share of the height; a scrolling grid
 * keeps a tile no taller than the box. The stage sets it on every tile, so no engine has to
 * derive a flex item's height from `aspect-ratio` (WebKit collapsed the tiles to a thin strip).
 * `null` before the first measure, when the CSS fallback lays the grid out.
 */
export function callGridTileSize(fit: CallGridFit, width: number, height: number, gap = 8,
  aspect = CALL_TILE_ASPECT): CallGridTileSize | null {
  if (width <= 0 || height <= 0 || fit.rows <= 0) return null;
  const tileAspect = aspect > 0 ? aspect : CALL_TILE_ASPECT;
  const columns = Math.max(1, fit.columns);
  const columnWidth = (width - gap * (columns - 1)) / columns;
  const rowHeight = fit.scroll ? height : (height - gap * (fit.rows - 1)) / fit.rows;
  const tileWidth = Math.floor(Math.min(columnWidth, rowHeight * tileAspect));
  if (tileWidth <= 0) return null;
  return { width: tileWidth, height: Math.floor(tileWidth / tileAspect) };
}

/** A voice-only strip's square tile, in px: one comfortable size, smaller on a phone. */
export const CALL_STRIP_TILE = { desktop: 104, phone: 84 } as const;

export interface CallStripFit {
  rows: 1 | 2;
  columns: number;
  /** More people than two full rows hold: the two rows scroll sideways. */
  scroll: boolean;
}

/**
 * The least height of the call and its chat together for a voice strip of two rows: below it (a
 * short window, or a narrow stage beside open side panels) the strip keeps one row that scrolls
 * sideways, so the chat under it keeps room for its messages and composer.
 */
export const CALL_STRIP_TWO_ROW_MIN_PLACE = 640;

/**
 * A voice-only strip over the chat: equal `tile` px squares side by side, one row while they fit
 * the width, else two balanced rows (the longer one first), and past two full rows a two-row strip
 * that scrolls sideways; it never grows over the chat. `maxRows` 1 keeps a strip that does not fit
 * one row a single sideways-scrolling row. `width` 0 (before the first measure) answers one row.
 */
export function callStripFit(count: number, width: number, tile: number, gap = 8,
  maxRows: 1 | 2 = 2): CallStripFit {
  const total = Math.max(0, Math.trunc(count));
  const perRow = width <= 0 ? Math.max(1, total)
    : Math.max(1, Math.floor((width + gap) / (tile + gap)));
  if (total <= perRow) return { rows: 1, columns: Math.max(1, total), scroll: false };
  if (maxRows === 1) return { rows: 1, columns: total, scroll: true };
  const columns = Math.ceil(total / 2);
  return { rows: 2, columns, scroll: columns > perRow };
}

/** Whether the tile shows a picture now: a live camera or screen, this device's own, or the last
 * frame while it reconnects. A strip with a picture grows to show it. */
export function tileHasPicture(tile: Pick<CallTile, "state">): boolean {
  return tile.state === "live" || tile.state === "screen-watched" ||
    tile.state === "own-camera" || tile.state === "own-screen" ||
    tile.state === "reconnecting";
}

/**
 * The registry key a drawn tile holds the stage of, whatever its state, so its video keeps coming
 * and a paused one resumes; `null` for an off-page camera, this device's own tiles and a camera
 * that is off.
 */
export function stageHoldKey(tile: CallTile): string | null {
  return tile.offPage ? null : tile.key;
}

/** The tile's stable FLIP key, so a tile moving between the grid and the focus slot animates. */
export function tileFlipKey(tile: CallTile): string {
  return tile.kind === "camera" ? `camera:${tile.personKey}` : `screen:${tile.personKey}:${tile.key}`;
}

/** A box on screen, as `getBoundingClientRect` gives it. */
export interface ScreenBox {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/**
 * Whether a press at `x`, `y` lands on a watched screen's control bar (volume, stats, Draw, Full
 * screen, Stop watching): the tile's whole-picture Watch press under it must then do nothing,
 * whatever order an engine stacked the two in. No bar (`null`) never matches.
 */
export function pressOnTileBar(x: number, y: number, bar: ScreenBox | null): boolean {
  if (bar === null) return false;
  return x >= bar.left && x <= bar.right && y >= bar.top && y <= bar.bottom;
}
