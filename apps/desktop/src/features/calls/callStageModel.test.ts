import { describe, expect, it, vi } from "vitest";

import type { AnnouncedStream, StreamPeer } from "../../bridge/screenShareBridge";
import {
  CALL_GRID_MIN_TILE_WIDTH, CALL_TILE_ASPECT, callGridFit, callGridTileSize, callStageLayout, callStageTiles, pressOnTileBar, callStripFit, screenTileState, stageHoldKey,
  stripColumnCount, tileFlipKey, tileHasPicture,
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
    video: true, ended: null, session: 1, canvasVersion: 0, ...change };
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

  it("shows the picture when live, a paused mark when no video comes, and why when full", () => {
    const key = "1:d:camera";
    expect(stateOf(callStageTiles(input({ streams: [camera(AIKO)],
      media: new Map([[key, media(key, "camera")]]) })), "1:d")).toBe("live");
    expect(stateOf(callStageTiles(input({ streams: [camera(AIKO)],
      media: new Map([[key, media(key, "camera", { phase: "idle", playing: false,
        ended: { reason: "full", seq: 1 } })]]) })), "1:d")).toBe("full");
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

  it("carries a camera's orientation from its stream or picture, and the own camera's", () => {
    const portrait = { ...camera(AIKO), info: { generation: "1", sound: false,
      encodings: [{ id: 0, codec: "h264_annexb" as const, width: 360, height: 640, fps: 30,
        bitrateKbps: 600, temporalLayers: 0 }] },
    };
    const remote = callStageTiles(input({ streams: [portrait] }))
      .find(tile => tile.id === "1:d:camera");
    expect(remote?.orientation).toBe("portrait");
    const landscape = callStageTiles(input({
      streams: [camera(AIKO)],
      media: new Map([["1:d:camera", media("1:d:camera", "camera",
        { size: { width: 640, height: 360 } }) as StageMedia]]),
    })).find(tile => tile.id === "1:d:camera");
    expect(landscape?.orientation).toBe("landscape");
    const own = callStageTiles(input({ ownCamera: true, ownCameraOrientation: "portrait" }))
      .find(tile => tile.id === "self:camera");
    expect(own?.orientation).toBe("portrait");
  });
});

describe("layouts", () => {
  it("is a grid with the open screen as its own live tile, not a Watch gate", () => {
    const key = "2:d:screen";
    const source = input({ streams: [camera(AIKO), screen(KENJI)],
      watchedScreen: key, media: new Map([[key, media(key, "screen")]]),
      people: [person(SELF, "You", true), person(AIKO, "Aiko"), person(KENJI, "Kenji")] });
    const layout = callStageLayout(source, callStageTiles(source));
    expect(layout.mode).toBe("grid");
    expect(layout.grid).toHaveLength(4);
    expect(layout.grid.filter(tile => tile.kind === "camera")).toHaveLength(3);
    expect(layout.grid.find(tile => tile.kind === "screen")?.state).toBe("screen-watched");
    expect(layout.focused).toBeNull();
  });

  it("enlarges a watched screen on its Watch and keeps every camera in the strip", () => {
    const source = input({ streams: [camera(AIKO), screen(KENJI)],
      watchedScreen: "2:d:screen", pinned: "2:d:screen",
      people: [person(SELF, "You", true), person(AIKO, "Aiko"), person(KENJI, "Kenji")] });
    const layout = callStageLayout(source, callStageTiles(source));
    expect(layout.mode).toBe("focus");
    expect(layout.focused?.kind).toBe("screen");
    expect(layout.focused?.id).toBe("2:d:screen");
    expect(layout.strip.some(tile => tile.id === "1:d:camera")).toBe(true);
  });

  it("focuses a pinned camera, and a screen card (not open) never takes the slot", () => {
    const pinned = input({ streams: [camera(AIKO), screen(KENJI)], pinned: "1:d:camera",
      people: [person(SELF, "You", true), person(AIKO, "Aiko"), person(KENJI, "Kenji")] });
    expect(callStageLayout(pinned, callStageTiles(pinned)).focused?.id).toBe("1:d:camera");
    const card = { ...pinned, pinned: "2:d:screen" };
    expect(callStageLayout(card, callStageTiles(card)).focused).toBeNull();
  });

  it("marks a second live screen as Switch, and the first as the picture", () => {
    const key = "1:d:screen";
    const source = input({ streams: [screen(AIKO, "1"), screen(KENJI, "2")],
      watchedScreen: key, media: new Map([[key, media(key, "screen")]]),
      people: [person(SELF, "You", true), person(AIKO, "Aiko"), person(KENJI, "Kenji")] });
    const tiles = callStageTiles(source);
    expect(tiles.find(tile => tile.id === "1:d:screen")?.state).toBe("screen-watched");
    expect(tiles.find(tile => tile.id === "2:d:screen")?.alternate).toBe(true);
  });

  it("gives a phone's one-to-one call the peer big and this device small", () => {
    const source = input({ device: "phone", streams: [camera(AIKO)] });
    const layout = callStageLayout(source, callStageTiles(source));
    expect(layout.mode).toBe("one-to-one");
    expect(layout.big?.id).toBe("1:d:camera");
    expect(layout.small.map(tile => tile.id)).toEqual(["self:camera"]);
  });

  it("keeps a phone's voice-only strip as two equal squares, and a camera's picture big", () => {
    const voice = input({ device: "phone", strip: true });
    expect(callStageLayout(voice, callStageTiles(voice)).mode).toBe("grid");
    const video = input({ device: "phone", strip: true, streams: [camera(AIKO)],
      media: new Map([["1:d:camera", media("1:d:camera", "camera")]]) });
    expect(callStageLayout(video, callStageTiles(video)).mode).toBe("one-to-one");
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

describe("the grid's 16:9 fit", () => {
  it("takes the count with the largest tiles that still fit the box", () => {
    expect(callGridFit(5, 436, 540)).toEqual({ columns: 2, rows: 3, scroll: false });
    expect(callGridFit(1, 900, 600)).toEqual({ columns: 1, rows: 1, scroll: false });
    expect(callGridFit(4, 900, 600)).toEqual({ columns: 2, rows: 2, scroll: false });
  });

  it("never leaves a portrait strip: a tall narrow box stacks fewer, larger tiles", () => {
    const narrow = callGridFit(5, 180, 600);
    expect(narrow.columns).toBe(1);
    expect(narrow.rows).toBe(5);
  });

  it("scrolls rather than shrinking a full call to unreadable strips", () => {
    const fit = callGridFit(16, 130, 200);
    expect(fit.scroll).toBe(true);
    expect(fit.columns).toBe(1);
  });

  it("has a stable answer before the first measurement", () => {
    expect(callGridFit(1, 0, 0).columns).toBe(1);
    expect(callGridFit(4, 0, 0).columns).toBe(2);
    expect(callGridFit(9, 0, 0).columns).toBe(3);
    expect(callGridFit(0, 0, 0)).toEqual({ columns: 1, rows: 0, scroll: false });
  });
});

describe("a direct call with a screen share on the desktop stage", () => {
  // The grid box the stage measures in the preview harness (screen-share-dm, Sky): the strip
  // over the chat at 1024 x 700 and 1440 x 900, a tall 900 x 1400 window, and the large stage.
  const BOXES: [string, number, number][] = [
    ["1024 x 700", 702, 221], ["1440 x 900", 824, 325], ["900 x 1400", 602, 585],
    ["large 1440 x 900", 824, 700],
  ];
  const key = "1:d:screen";
  const source = input({ streams: [screen(AIKO)], watchedScreen: key,
    media: new Map([[key, media(key, "screen")]]) });
  const tiles = callStageTiles(source);
  const layout = callStageLayout(source, tiles);

  it("lays out both people and the screen as a grid with a picture, not a voice strip", () => {
    expect(layout.mode).toBe("grid");
    expect(layout.grid.map(tile => tile.state)).toEqual(["camera-off", "camera-off",
      "screen-watched"]);
    expect(layout.grid.some(tileHasPicture)).toBe(true);
  });

  it.each(BOXES)("gives every tile a real 16:9 box that fits the stage at %s", (_, w, h) => {
    const fit = callGridFit(layout.grid.length, w, h);
    expect(fit.scroll).toBe(false);
    const size = callGridTileSize(fit, w, h);
    expect(size).not.toBeNull();
    expect(size!.height).toBeGreaterThanOrEqual(120);
    expect(Math.abs(size!.width / size!.height - CALL_TILE_ASPECT)).toBeLessThan(0.02);
    expect(fit.columns * size!.width + (fit.columns - 1) * 8).toBeLessThanOrEqual(w);
    expect(fit.rows * size!.height + (fit.rows - 1) * 8).toBeLessThanOrEqual(h);
  });

  it("keeps a scrolling grid's tile no taller than the box and waits for the first measure", () => {
    const fit = callGridFit(3, 1500, 60);
    const size = callGridTileSize(fit, 1500, 60)!;
    expect(size.height).toBeLessThanOrEqual(60);
    expect(callGridTileSize(callGridFit(3, 0, 0), 0, 0)).toBeNull();
    expect(callGridTileSize(callGridFit(0, 800, 600), 800, 600)).toBeNull();
  });
});

describe("the voice-only square fit", () => {
  it("gives two people equal squares side by side in a landscape stage", () => {
    expect(callGridFit(2, 660, 620, 8, 1)).toEqual({ columns: 2, rows: 1, scroll: false });
  });

  it("stacks them when the stage is tall and narrow", () => {
    expect(callGridFit(2, 360, 900, 8, 1)).toEqual({ columns: 1, rows: 2, scroll: false });
  });

  it("keeps nine avatars in three equal rows when the box has the height", () => {
    const fit = callGridFit(9, 478, 550, 8, 1);
    expect(fit.columns).toBe(3);
    expect(fit.rows).toBe(3);
    expect(fit.scroll).toBe(false);
  });
});

describe("the voice-only strip over the chat", () => {
  it("keeps everyone on one row while the squares fit the width", () => {
    expect(callStripFit(2, 900, 104)).toEqual({ rows: 1, columns: 2, scroll: false });
    expect(callStripFit(8, 900, 104)).toEqual({ rows: 1, columns: 8, scroll: false });
  });

  it("wraps to two balanced rows, then scrolls sideways past two full rows", () => {
    expect(callStripFit(9, 900, 104)).toEqual({ rows: 2, columns: 5, scroll: false });
    expect(callStripFit(5, 343, 84)).toEqual({ rows: 2, columns: 3, scroll: false });
    expect(callStripFit(9, 343, 84)).toEqual({ rows: 2, columns: 5, scroll: true });
  });

  it("keeps one sideways-scrolling row in a short place, so the chat keeps its room", () => {
    // Horizon at 1024 x 700: a narrow stage beside the members panel, a short place.
    expect(callStripFit(5, 322, 104, 8, 1)).toEqual({ rows: 1, columns: 5, scroll: true });
    expect(callStripFit(2, 322, 104, 8, 1)).toEqual({ rows: 1, columns: 2, scroll: false });
    expect(callStripFit(5, 322, 104)).toEqual({ rows: 2, columns: 3, scroll: true });
  });

  it("answers one row before the first measure and for an empty call", () => {
    expect(callStripFit(9, 0, 104)).toEqual({ rows: 1, columns: 9, scroll: false });
    expect(callStripFit(0, 900, 104)).toEqual({ rows: 1, columns: 1, scroll: false });
  });
});

describe("the strip's whole tiles", () => {
  it("shows three whole tiles in a nudge-wide stage and two in a phone's", () => {
    expect(stripColumnCount(360)).toBe(3);
    expect(stripColumnCount(341)).toBe(2);
    expect(stripColumnCount(286)).toBe(2);
  });

  it("never makes a tile under 110 px or over 220 px", () => {
    for (const width of [220, 286, 341, 360, 500, 700, 1000]) {
      const columns = stripColumnCount(width);
      const tile = (width - (columns - 1) * 12) / columns;
      expect(tile).toBeGreaterThanOrEqual(110);
      expect(tile).toBeLessThanOrEqual(220);
    }
  });
});

it("knows which tiles show a picture, so the strip grows to show it", () => {
  expect(tileHasPicture({ state: "live" })).toBe(true);
  expect(tileHasPicture({ state: "screen-watched" })).toBe(true);
  expect(tileHasPicture({ state: "own-camera" })).toBe(true);
  expect(tileHasPicture({ state: "own-screen" })).toBe(true);
  expect(tileHasPicture({ state: "reconnecting" })).toBe(true);
  expect(tileHasPicture({ state: "camera-off" })).toBe(false);
  expect(tileHasPicture({ state: "connecting" })).toBe(false);
  expect(tileHasPicture({ state: "paused" })).toBe(false);
  expect(tileHasPicture({ state: "cannot-play" })).toBe(false);
  expect(tileHasPicture({ state: "screen-not-watched" })).toBe(false);
});

it("holds the stage of every drawn remote tile, paused or live, and of no off-page camera", () => {
  const cameraKey = "1:d:camera";
  const screenKey = "1:d:screen";
  const tiles = callStageTiles(input({
    ownCamera: true,
    streams: [camera(AIKO), screen(AIKO), camera(KENJI)],
    people: [person(SELF, "You", true), person(AIKO, "Aiko"), person(KENJI, "Kenji")],
    media: new Map([[cameraKey, media(cameraKey, "camera", { video: false })],
      [screenKey, media(screenKey, "screen")]]),
    watchedScreen: screenKey,
    visibleCameras: new Set([cameraKey]),
  }));
  const tile = (id: string) => tiles.find(each => each.id === id)!;
  expect(tile(cameraKey).state).toBe("paused");
  expect(stageHoldKey(tile(cameraKey))).toBe(cameraKey);
  expect(stageHoldKey(tile(screenKey))).toBe(screenKey);
  expect(tile("2:d:camera").offPage).toBe(true);
  expect(stageHoldKey(tile("2:d:camera"))).toBeNull();
  expect(stageHoldKey(tile("self:camera"))).toBeNull();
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
    video: true, ended: null, stats: null,
  };
  const view: StageMedia = entry;
  expect(view.session).toBe(3);
});

describe("a watched screen's control bar over the picture", () => {
  const bar = { left: 600, top: 500, right: 900, bottom: 540 };

  it("keeps a press on the bar from reaching the whole-picture Watch press", () => {
    expect(pressOnTileBar(750, 520, bar)).toBe(true);
    expect(pressOnTileBar(600, 500, bar)).toBe(true);
    expect(pressOnTileBar(900, 540, bar)).toBe(true);
  });

  it("lets a press elsewhere on the picture, or on a tile without a bar, through", () => {
    expect(pressOnTileBar(300, 300, bar)).toBe(false);
    expect(pressOnTileBar(750, 541, bar)).toBe(false);
    expect(pressOnTileBar(750, 520, null)).toBe(false);
  });

  it("stacks the bar above the Watch press, the pen and the remote-control layer", async () => {
    const { readFileSync } = await vi.importActual<{
      readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
    const css = readFileSync(new URL("./call-media.css", import.meta.url), "utf8");
    const LAYERS = ["behind", "base", "raised", "overlay", "tooltip"];
    const layerOf = (selector: string) => {
      const start = css.indexOf(`
  ${selector} {`);
      expect(start, selector).toBeGreaterThan(-1);
      const rule = css.slice(start, css.indexOf("}", start));
      const token = /z-index:var\(--hub-layer-local-(\w+)\)/.exec(rule)?.[1];
      expect(token, selector).toBeDefined();
      return LAYERS.indexOf(token!);
    };
    const bar = layerOf(".call-tile-bar");
    expect(bar).toBeGreaterThan(layerOf(".call-tile-pin"));
    expect(bar).toBeGreaterThan(layerOf(".call-tile-draw[data-pen]"));
    expect(bar).toBeGreaterThan(layerOf(".call-tile-control"));
  });
});

describe("the avatar of a camera-off tile beside a focused picture", () => {
  it("is sized to its 16:9 strip tile, never the fixed 120 px stage avatar", async () => {
    const { readFileSync } = await vi.importActual<{
      readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
    const css = readFileSync(new URL("../../styles/skins/voice.css", import.meta.url), "utf8");
    const sizeOf = (selector: string) => {
      const start = css.indexOf(`\n${selector} {`);
      expect(start, selector).toBeGreaterThan(-1);
      const rule = css.slice(start, css.indexOf("}", start));
      const match = /inline-size: clamp\((\d+)px, (\d+)cqi, (\d+)px\)/.exec(rule);
      expect(match, selector).not.toBeNull();
      return { min: Number(match![1]), scale: Number(match![2]), max: Number(match![3]) };
    };
    const strip = sizeOf(".call-strip-list > .call-tile .call-tile-avatar > " +
      ".hub-scope-avatar.hub-part-root");
    // The smallest strip tile (`stripColumnCount`: 110 px wide, 62 px tall) still holds it.
    expect(strip.min).toBeLessThanOrEqual(110 * 9 / 16 - 24);
    // The avatar scales with the tile below the tile's height (56.25cqi) with room for the name.
    expect(strip.scale).toBeLessThan(56.25 - 16);
    expect(strip.max).toBeLessThan(120);
    const focus = sizeOf(".call-focus-frame > .call-tile .call-tile-avatar > " +
      ".hub-scope-avatar.hub-part-root");
    expect(focus.scale).toBeLessThan(56.25 - 16);
  });
});

/** The stage boxes the voice-layout audit checks: the room the call bar leaves in each window. */
const STAGE_BOXES: ReadonlyArray<readonly [string, number, number]> = [
  ["1024x700", 700, 420], ["1440x900", 1100, 600], ["1920x1080", 1500, 760],
  ["900x1400", 560, 1000],
];

describe("every grid tile at the audited window sizes", () => {
  for (const [label, width, height] of STAGE_BOXES) {
    for (const count of [1, 2, 3, 4, 6, 9, 12, 16]) {
      for (const aspect of [CALL_TILE_ASPECT, 1]) {
        it(`${count} tiles of ${aspect === 1 ? "1:1" : "16:9"} in ${label} keep their shape in the box`, () => {
          const fit = callGridFit(count, width, height, 8, aspect);
          const size = callGridTileSize(fit, width, height, 8, aspect)!;
          expect(size).not.toBeNull();
          // Shape: within one px of the aspect (the sizes are whole px).
          expect(Math.abs(size.width / size.height - aspect)).toBeLessThan(0.05);
          // Every row of the grid fits the width; a non-scrolling grid fits the height too.
          expect(size.width * fit.columns + 8 * (fit.columns - 1)).toBeLessThanOrEqual(width + 0.5);
          if (!fit.scroll) {
            expect(size.height * fit.rows + 8 * (fit.rows - 1)).toBeLessThanOrEqual(height + 0.5);
          } else {
            expect(size.height).toBeLessThanOrEqual(height);
          }
          // Readable: no tile under a face and a name (96 px wide) for up to 12 people.
          if (count <= 12) expect(size.width).toBeGreaterThanOrEqual(CALL_GRID_MIN_TILE_WIDTH);
          // No empty column: every column of the grid holds a tile.
          expect(fit.columns).toBeLessThanOrEqual(count);
        });
      }
    }
  }
});

describe("a crowded call keeps readable tiles", () => {
  it("never packs a 25-person call into tiles under the readable width", () => {
    for (const [, width, height] of STAGE_BOXES) {
      const fit = callGridFit(25, width, height);
      const size = callGridTileSize(fit, width, height)!;
      expect(size.width, `${width}x${height}`).toBeGreaterThanOrEqual(CALL_GRID_MIN_TILE_WIDTH);
    }
  });
});

it("shows a retryable failure for a lost screen until the viewer stops", () => {
  const failed = media("1:d:screen", "screen", {
    phase: "idle", playing: false, ended: { reason: "link_lost", seq: 1 },
  });
  expect(screenTileState(failed, true)).toBe("cannot-play");
  expect(screenTileState(failed, false)).toBe("screen-not-watched");
});

it("presents the fullscreen tile while its stage hold stays in the parent", async () => {
  const { readFileSync } = await vi.importActual<{
    readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
  const source = readFileSync(new URL("./CallTile.tsx", import.meta.url), "utf8");
  expect(source).toMatch(/holdStage\(held\)[\s\S]*return present\(\s*<li className="call-tile"/);
});
