import { describe, expect, it } from "vitest";

import type { AnnouncedStream, StreamPeer } from "../../bridge/screenShareBridge";
import {
  cameraIntentStep, fullRetryDelay, healthStep, initialHealth, selectSubscriptions,
  type SelectSubscriptionsInput,
} from "./callMediaModel";

const peer = (id: number, device = "d"): StreamPeer => ({ accountId: String(id), deviceId: device });

function stream(sharer: StreamPeer, track: "camera" | "screen", generation = "7"): AnnouncedStream {
  return { sharer, track, info: { generation, sound: track === "screen", encodings: [{
    id: 0, codec: "h264_annexb", width: 1_280, height: 720, fps: 30, bitrateKbps: 2_500,
    temporalLayers: 1,
  }] } };
}

function input(overrides: Partial<SelectSubscriptionsInput> = {}): SelectSubscriptionsInput {
  return {
    kind: "group",
    participants: [peer(0), peer(1), peer(2)],
    streams: [],
    tiles: [],
    pinned: null,
    watchedScreen: null,
    ignoredScreens: [],
    device: "desktop",
    page: 0,
    health: new Map(),
    ...overrides,
  };
}

describe("camera consent and retry", () => {
  it("requires local consent and consumes a request once, including failed capture", () => {
    const request = { callId: "activation:join", requested: true, ready: false, granted: true };
    const initial = cameraIntentStep(null, request, null);
    expect(initial.start).toBe(false);
    const ready = { ...request, ready: true };
    expect(cameraIntentStep(initial.intent, ready, null).intent?.consumed).toBe(false);
    const start = cameraIntentStep(initial.intent, ready, true);
    expect(start.start).toBe(true);
    expect(cameraIntentStep(start.intent, ready, true).start).toBe(false);
    expect(cameraIntentStep(initial.intent, { ...ready, granted: false }, true).start).toBe(false);
    expect(cameraIntentStep(initial.intent, ready, false).intent?.consumed).toBe(true);
    expect(cameraIntentStep(null, ready, true).start).toBe(false);
    expect(cameraIntentStep(initial.intent, ready, true, true).start).toBe(false);
    expect(cameraIntentStep(start.intent, null, true).intent).toBeNull();
  });

  it("asks a full sharer again after 15 s, doubling to a minute", () => {
    const delays = [null, 15_000, 30_000, 60_000].map(fullRetryDelay);
    expect(delays).toEqual([15_000, 30_000, 60_000, 60_000]);
  });
});

describe("which tiles subscribe", () => {
  it("subscribes only visible camera tiles that a peer announced", () => {
    const streams = [stream(peer(1), "camera"), stream(peer(2), "camera")];
    const selection = selectSubscriptions(input({
      streams,
      tiles: [{ peer: peer(1), track: "camera", height: 180 }],
    }));
    expect(selection.wants.map((want) => want.key)).toEqual(["1:d:camera"]);
    expect(selection.wants[0]?.ask.encoding).toBe(1);
  });

  it("asks low below 300 CSS px and main at or above it, with maxHeight 0, 360 or 720", () => {
    const streams = [stream(peer(1), "camera"), stream(peer(2), "camera")];
    const short = selectSubscriptions(input({ streams, tiles: [
      { peer: peer(1), track: "camera", height: 299 },
    ] }));
    expect(short.wants[0]?.ask).toEqual({ encoding: 1, maxTemporal: 1, maxHeight: 0 });
    const tall = selectSubscriptions(input({ streams, tiles: [
      { peer: peer(1), track: "camera", height: 300 },
    ], participants: [peer(0), peer(1)] }));
    expect(tall.wants[0]?.ask).toEqual({ encoding: 0, maxTemporal: 1, maxHeight: 360 });
    const large = selectSubscriptions(input({ streams, tiles: [
      { peer: peer(1), track: "camera", height: 720 },
    ], participants: [peer(0), peer(1)] }));
    expect(large.wants[0]?.ask.maxHeight).toBe(720);
  });

  it("holds at most 16 camera tiles a page and 2 main pictures on a desktop", () => {
    const people = Array.from({ length: 18 }, (_, index) => peer(index));
    const streams = people.map((person) => stream(person, "camera"));
    const tiles = people.map((person) => ({ peer: person, track: "camera" as const, height: 480 }));
    const first = selectSubscriptions(input({
      participants: people, streams, tiles, device: "desktop",
    }));
    expect(first.wants).toHaveLength(16);
    expect(first.mainCount).toBe(2);
    expect(first.pages).toBe(2);
    const second = selectSubscriptions(input({
      participants: people, streams, tiles, device: "desktop", page: 1,
    }));
    expect(second.wants).toHaveLength(2);
    expect(second.page).toBe(1);
  });

  it("holds at most 4 camera tiles and 1 main picture on a phone", () => {
    const people = Array.from({ length: 9 }, (_, index) => peer(index));
    const streams = people.map((person) => stream(person, "camera"));
    const tiles = people.map((person) => ({ peer: person, track: "camera" as const, height: 400 }));
    const selection = selectSubscriptions(input({
      participants: people, streams, tiles, device: "phone",
    }));
    expect(selection.wants).toHaveLength(4);
    expect(selection.mainCount).toBe(1);
    expect(selection.pages).toBe(3);
  });

  it("starts a viewer's paging just after itself", () => {
    const people = [peer(0), peer(1), peer(2), peer(3)];
    const streams = people.map((person) => stream(person, "camera"));
    const tiles = people.map((person) => ({ peer: person, track: "camera" as const, height: 180 }));
    const selection = selectSubscriptions(input({
      participants: people, streams, tiles, device: "phone", self: peer(2),
    }));
    expect(selection.wants.map((want) => want.key)).toEqual([
      "3:d:camera", "0:d:camera", "1:d:camera", "2:d:camera",
    ]);
  });
});

describe("screens that open on their own", () => {
  const two = input({
    kind: "dm",
    participants: [peer(0), peer(1)],
    streams: [stream(peer(1), "screen")],
  });

  it("opens a DM's screen at once", () => {
    const selection = selectSubscriptions(two);
    expect(selection.screen).toEqual({ peer: peer(1), generation: "7" });
    expect(selection.autoScreen).toBe(true);
    expect(selection.wants.find((want) => want.track === "screen")?.ask)
      .toEqual({ encoding: 0, maxTemporal: 1, maxHeight: 720 });
  });

  it("opens a small group's screen at once, and keeps it when the group grows past four", () => {
    const small = selectSubscriptions(input({
      kind: "group", participants: [peer(0), peer(1), peer(2), peer(3)],
      streams: [stream(peer(1), "screen")],
    }));
    expect(small.autoScreen).toBe(true);
    const grown = selectSubscriptions(input({
      kind: "group", participants: [peer(0), peer(1), peer(2), peer(3), peer(4)],
      streams: [stream(peer(1), "screen")], watchedScreen: small.screen,
    }));
    expect(grown.screen).toEqual(small.screen);
    expect(grown.autoScreen).toBe(false);
  });

  it("never opens a Space screen on its own", () => {
    const selection = selectSubscriptions(input({
      kind: "space", streams: [stream(peer(1), "screen")],
    }));
    expect(selection.screen).toBeNull();
    expect(selection.wants.some((want) => want.track === "screen")).toBe(false);
  });

  it("opens the first of two live screens and leaves the second to Watch", () => {
    const selection = selectSubscriptions(input({
      kind: "dm", participants: [peer(0), peer(1), peer(2)],
      streams: [stream(peer(1), "screen", "1"), stream(peer(2), "screen", "2")],
    }));
    expect(selection.screen).toEqual({ peer: peer(1), generation: "1" });
    expect(selection.wants.filter((want) => want.track === "screen")).toHaveLength(1);
  });

  it("does not reopen a screen this device stopped, but opens its next share", () => {
    const stopped = selectSubscriptions(input({
      kind: "dm", participants: [peer(0), peer(1)],
      streams: [stream(peer(1), "screen", "1")], ignoredScreens: ["1:d:1"],
    }));
    expect(stopped.screen).toBeNull();
    const restarted = selectSubscriptions(input({
      kind: "dm", participants: [peer(0), peer(1)],
      streams: [stream(peer(1), "screen", "2")], ignoredScreens: ["1:d:1"],
    }));
    expect(restarted.screen).toEqual({ peer: peer(1), generation: "2" });
  });

  it("keeps a watched screen and lowers it to T0 when the viewer is in trouble", () => {
    const selection = selectSubscriptions(input({
      kind: "space", streams: [stream(peer(1), "screen")],
      watchedScreen: { peer: peer(1), generation: "7" },
      health: new Map([["1:d:screen", true]]),
    }));
    expect(selection.wants.find((want) => want.track === "screen")?.ask.maxTemporal).toBe(0);
  });
});

describe("a viewer in trouble lowers itself first", () => {
  it("lowers a main camera after two troubled seconds and climbs back after ten healthy ones", () => {
    let state = initialHealth();
    state = healthStep(state, true, 0);
    expect(state.lowered).toBe(false);
    state = healthStep(state, true, 2_000);
    expect(state.lowered).toBe(true);
    state = healthStep(state, false, 3_000);
    expect(state.lowered).toBe(true);
    state = healthStep(state, false, 13_000);
    expect(state.lowered).toBe(false);
  });

  it("turns a lowered main camera into a low ask and leaves a healthy one main", () => {
    const streams = [stream(peer(1), "camera")];
    const selection = selectSubscriptions(input({
      streams, tiles: [{ peer: peer(1), track: "camera", height: 480 }],
      participants: [peer(0), peer(1)],
      health: new Map([["1:d:camera", true]]),
    }));
    expect(selection.wants[0]?.ask).toEqual({ encoding: 1, maxTemporal: 0, maxHeight: 0 });
  });
});
