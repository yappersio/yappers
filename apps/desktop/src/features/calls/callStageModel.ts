// The call stage's tiles (M6; design 4.12): a pure model from the call's people, the streams they
// announce and the registry's per-subscription state to the tiles a stage draws and how they are
// arranged. Every state of the design's table comes from here; the components only render it.
//
//   const tiles = callStageTiles(input);
//   const layout = callStageLayout({ ...input, tiles });
//   layout.focused                         // the watched screen or the pinned tile
//   layout.grid / layout.strip             // the same tiles, arranged
//
// Layouts: **grid** when nothing is watched or pinned, **focus** when a screen is watched or a
// tile is pinned (a watched screen wins), and **one-to-one** on a phone with two people. A screen
// that is announced but not watched is a card with Watch; a watched screen is the picture. A
// camera that is off keeps its avatar tile, so cameras stay visible while a screen is watched.

import type { AnnouncedStream, MediaTrack, StreamPeer, StreamInfo } from "../../bridge/screenShareBridge";
import type { CallKind } from "./callMediaModel";
import { mediaPeerKey } from "./callMediaModel";

export type CallTileState =
  | "camera-off"
  | "connecting"
  | "live"
  | "paused"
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
  notice: "reconnecting" | "catching_up" | null;
  video: boolean;
  serving: number | null;
  ended: { reason: string; seq: number } | null;
  session: number;
  canvasVersion: number;
}

export interface CallTile {
  /** Stable across layouts: a media key, or `self:camera` / `self:screen`. */
  id: string;
  kind: CallTileKind;
  /** The registry key whose canvas this tile shows; `null` for an avatar or the own preview. */
  key: string | null;
  peer: StreamPeer | null;
  personKey: string;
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
  /** The media key the runtime asks for (a screen can be not watched and have none). */
  media: string | null;
  /** A camera on another page: kept for the page count, never drawn. */
  offPage: boolean;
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
  kind: CallKind;
  device: "desktop" | "phone";
  page: number;
  pages: number;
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

const NO_MEDIA: StageMedia = {
  key: "",
  track: "camera",
  phase: "idle",
  info: null,
  playing: false,
  notice: null,
  video: true,
  serving: null,
  ended: null,
  session: 0,
  canvasVersion: 0,
};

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
        return "paused";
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
    if (media.serving !== null && media.serving !== 0) return "paused";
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
        return "paused";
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
          id: "self:camera", kind: "camera", key: null, peer: null, personKey: person.key,
          name: person.name, screen: false, state: "own-camera", session: 0, canvasVersion: 0,
          pinned: input.pinned === "self:camera", focused: false, sound: false, media: null,
          offPage: false,
        });
      } else {
        tiles.push({
          id: "self:camera", kind: "camera", key: null, peer: null, personKey: person.key,
          name: person.name, screen: false, state: "camera-off", session: 0, canvasVersion: 0,
          pinned: false, focused: false, sound: false, media: null, offPage: false,
        });
      }
    } else {
      const key = cameraKey(peer);
      const media = input.media.get(key);
      const offPage = cameraStream !== undefined && input.visibleCameras.size > 0 &&
        !input.visibleCameras.has(key);
      tiles.push({
        id: key, kind: "camera", key: cameraStream === undefined ? null : key, peer,
        personKey: person.key, name: person.name, screen: false,
        state: cameraTileState(media, cameraStream !== undefined),
        session: media?.session ?? 0, canvasVersion: media?.canvasVersion ?? 0,
        pinned: input.pinned === key, focused: false, sound: false, media: key, offPage,
      });
    }
    if (own && input.ownScreen) {
      tiles.push({
        id: "self:screen", kind: "screen", key: null, peer: null, personKey: person.key,
        name: person.name, screen: true, state: "own-screen", session: 0, canvasVersion: 0,
        pinned: false, focused: false, sound: false, media: null, offPage: false,
      });
    } else if (!own) {
      for (const stream of screens.filter((each) => samePeer(each.sharer, peer))) {
        const key = screenKey(stream.sharer);
        const media = input.media.get(key) ?? (stream.info === undefined ? undefined : undefined);
        const watched = input.watchedScreen === key;
        tiles.push({
          id: key, kind: "screen", key, peer: stream.sharer, personKey: person.key,
          name: person.name, screen: true, state: screenTileState(media, watched),
          session: media?.session ?? 0, canvasVersion: media?.canvasVersion ?? 0,
          pinned: false, focused: false, sound: stream.info.sound,
          media: key, offPage: false,
        });
      }
    }
  }
  return tiles;
}

/** The layout for the tiles: grid, focus, or a phone's one-to-one picture. */
export function callStageLayout(input: CallStageInput, tiles: readonly CallTile[]): CallStageLayout {
  const drawn = tiles.filter((tile) => !tile.offPage);
  const watched = input.watchedScreen === null ? null
    : drawn.find((tile) => tile.kind === "screen" && tile.id === input.watchedScreen) ?? null;
  const pinned = input.pinned === null ? null
    : drawn.find((tile) => tile.id === input.pinned) ?? null;
  const focused = watched ?? pinned;
  const oneToOne = input.device === "phone" && input.people.filter((person) => !person.isLocal).length === 1;
  if (oneToOne) {
    const remote = input.people.find((person) => !person.isLocal);
    const big = focused ?? (remote === undefined ? null
      : drawn.find((tile) => tile.kind === "camera" && tile.personKey === remote.key) ?? null);
    const small = drawn.filter((tile) => tile !== big && tile.kind === "camera");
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

/** The tile's stable FLIP key, so a tile moving between the grid and the focus slot animates. */
export function tileFlipKey(tile: CallTile): string {
  return tile.kind === "camera" ? `camera:${tile.personKey}` : `screen:${tile.personKey}:${tile.key}`;
}

/** A screen tile's visible name: "{name}'s screen", in the catalog's words. */
export function screenTileName(
  tile: CallTile,
  text: { screenOf(name: string): string },
): string {
  return tile.kind === "screen" ? text.screenOf(tile.name) : tile.name;
}
