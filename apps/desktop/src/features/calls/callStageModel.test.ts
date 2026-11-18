import { describe, expect, it } from "vitest";

import type { AnnouncedStream, StreamPeer } from "../../bridge/screenShareBridge";
import {
  callStageLayout, callStageTiles, screenTileState, tileFlipKey,
  type CallStageInput, type StageMedia, type StagePerson,
} from "./callStageModel";
import type { MediaEntryState } from "../screenShare/watchController";

const SELF: StreamPeer = { accountId: "0", deviceId: "self" };
const AIKO: StreamPeer = { accountId: "1", deviceId: "d" };
const KENJI: StreamPeer = { accountId: "2", deviceId: "d" };

function person(peer: StreamPeer, name: string, isLocal = false): StagePerson {
  return { key: `${peer.accountId}:${peer.deviceId}`, accountId: peer.accountId,
    deviceId: peer.deviceId, name, isLocal, muted: false, deafened: false };
}

function camera(peer: StreamPeer, generation = "1"): AnnouncedStream {
  return { sharer: peer, track: "camera",
    info: { generation, sound: false, encodings: [] } };
}

function screen(peer: StreamPeer, generation = "1"): AnnouncedStream {
  return { sharer: peer, track: "screen",
    info: { generation, sound: true, encodings: [] } };
}

function media(key: string, track: "camera" | "screen",
  change: Partial<StageMedia> = {}): StageMedia {
  return { key, track, phase: "watching", info: null, playing: true, notice: null,
    video: true, serving: null, ended: null, session: 1, canvasVersion: 0, ...change };
}

function input(overrides: Partial<CallStageInput> = {}): CallStageInput {
  return {
    people: [person(SELF, "You", true), person(AIKO, "Aiko")],
    streams: [],
    media: new Map(),
    ownCamera: false,
    ownScreen: false,
    watchedScreen: null,
    pinned: null,
    visibleCameras: new Set(["1:d:camera", "2:d:camera"]),
    kind: "dm",
    device: "desktop",
    page: 0,
    pages: 1,
    ...overrides,
  };
}

const stateOf = (tiles: ReturnType<typeof callStageTiles>, personKey: string) =>
  tiles.find(tile => tile.personKey === personKey && tile.kind === "camera")?.state;

describe("every tile state of the design's table", () => {
  it("shows an avatar for a camera that is off and a spinner for one connecting", () => {
    expect(stateOf(callStageTiles(input()), "1:d")).toBe("camera-off");
    expect(stateOf(callStageTiles(input({ streams: [camera(AIKO)] })), "1:d")).toBe("connecting");
  });

  it("shows the picture when live, and a paused mark for the sender's budget or a full refusal", () => {
    const key = "1:d:camera";
    expect(stateOf(callStageTiles(input({ streams: [camera(AIKO)],
      media: new Map([[key, media(key, "camera")]]) })), "1:d")).toBe("live");
    expect(stateOf(callStageTiles(input({ streams: [camera(AIKO)],
      media: new Map([[key, media(key, "camera", { playing: false, serving: 1 })]]) })),
      "1:d")).toBe("paused");
    expect(stateOf(callStageTiles(input({ streams: [camera(AIKO)],
      media: new Map([[key, media(key, "camera", { phase: "idle", playing: false,
        ended: { reason: "full", seq: 1 } })]]) })), "1:d")).toBe("paused");
    expect(stateOf(callStageTiles(input({ streams: [camera(AIKO)],
      media: new Map([[key, media(key, "camera", { playing: false, video: false })]]) })),
      "1:d")).toBe("paused");
  });

  it("shows the last picture dimmed while reconnecting and the cannot-play mark otherwise", () => {
    const key = "1:d:camera";
    expect(stateOf(callStageTiles(input({ streams: [camera(AIKO)],
      media: new Map([[key, media(key, "camera", { playing: false,
        notice: "reconnecting" })]]) })), "1:d")).toBe("reconnecting");
    expect(stateOf(callStageTiles(input({ streams: [camera(AIKO)],
      media: new Map([[key, media(key, "camera", { phase: "idle", playing: false,
        ended: { reason: "unsupported_codec", seq: 1 } })]]) })), "1:d"))
      .toBe("cannot-play");
  });

  it("shows an announced screen as a Watch card, and the picture once watched", () => {
    expect(screenTileState(undefined, false)).toBe("screen-not-watched");
    expect(screenTileState(undefined, true)).toBe("connecting");
    const key = "1:d:screen";
    expect(screenTileState(media(key, "screen"), false)).toBe("screen-not-watched");
    expect(screenTileState(media(key, "screen"), true)).toBe("screen-watched");
  });

  it("never decodes this device's own camera or screen", () => {
    const tiles = callStageTiles(input({ ownCamera: true, ownScreen: true }));
    expect(tiles.find(tile => tile.id === "self:camera")?.state).toBe("own-camera");
    expect(tiles.find(tile => tile.id === "self:screen")?.state).toBe("own-screen");
    expect(tiles.find(tile => tile.id === "self:camera")?.key).toBeNull();
  });
});

describe("layouts", () => {
  it("is a grid when nothing is watched or pinned", () => {
    const source = input({ streams: [camera(AIKO), screen(KENJI)],
      people: [person(SELF, "You", true), person(AIKO, "Aiko"), person(KENJI, "Kenji")] });
    const layout = callStageLayout(source, callStageTiles(source));
    expect(layout.mode).toBe("grid");
    expect(layout.grid).toHaveLength(4);
    expect(layout.grid.filter(tile => tile.kind === "camera")).toHaveLength(3);
    expect(layout.focused).toBeNull();
  });

  it("focuses a watched screen and keeps every camera in the strip", () => {
    const source = input({ streams: [camera(AIKO), screen(KENJI)],
      watchedScreen: "2:d:screen",
      people: [person(SELF, "You", true), person(AIKO, "Aiko"), person(KENJI, "Kenji")] });
    const layout = callStageLayout(source, callStageTiles(source));
    expect(layout.mode).toBe("focus");
    expect(layout.focused?.kind).toBe("screen");
    expect(layout.focused?.id).toBe("2:d:screen");
    expect(layout.strip.some(tile => tile.id === "1:d:camera")).toBe(true);
  });

  it("focuses a pinned camera, and a watched screen wins over the pin", () => {
    const pinned = input({ streams: [camera(AIKO), screen(KENJI)], pinned: "1:d:camera",
      people: [person(SELF, "You", true), person(AIKO, "Aiko"), person(KENJI, "Kenji")] });
    expect(callStageLayout(pinned, callStageTiles(pinned)).focused?.id).toBe("1:d:camera");
    const both = { ...pinned, watchedScreen: "2:d:screen" };
    expect(callStageLayout(both, callStageTiles(both)).focused?.id).toBe("2:d:screen");
  });

  it("gives a phone's one-to-one call the peer big and this device small", () => {
    const source = input({ device: "phone", streams: [camera(AIKO)] });
    const layout = callStageLayout(source, callStageTiles(source));
    expect(layout.mode).toBe("one-to-one");
    expect(layout.big?.id).toBe("1:d:camera");
    expect(layout.small.map(tile => tile.id)).toEqual(["self:camera"]);
  });

  it("gives a watched screen the big slot and the peer's camera a small one", () => {
    const source = input({ device: "phone", streams: [camera(AIKO), screen(AIKO)],
      watchedScreen: "1:d:screen", people: [person(SELF, "You", true), person(AIKO, "Aiko")] });
    const layout = callStageLayout(source, callStageTiles(source));
    expect(layout.mode).toBe("one-to-one");
    expect(layout.big?.id).toBe("1:d:screen");
    expect(layout.small.map(tile => tile.id)).toContain("1:d:camera");
  });
});

it("keeps a tile's FLIP key stable when it moves between the grid and the focus slot", () => {
  const key = "1:d:camera";
  const tile = callStageTiles(input({ streams: [camera(AIKO)],
    media: new Map([[key, media(key, "camera")]]) }))[1]!;
  expect(tileFlipKey(tile)).toBe("camera:1:d");
  expect(tileFlipKey({ ...tile, focused: true })).toBe("camera:1:d");
});

it("reports a media entry's state through the same shape the registry has", () => {
  const entry: MediaEntryState = {
    key: "1:d:camera", peer: AIKO, track: "camera", phase: "watching", session: 3,
    canvasVersion: 2, info: null, playing: true, size: null, notice: null, catchingUp: false,
    video: true, serving: null, ended: null, stats: null,
  };
  const view: StageMedia = entry;
  expect(view.session).toBe(3);
});
