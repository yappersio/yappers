import { expect, it, vi } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import type { AnnouncedStream, StreamPeer } from "../../bridge/screenShareBridge";
import { settle } from "../../test/settle";
import type {
  MediaAsk, MediaEntryState, MediaRegistry, MediaWantResult,
} from "../screenShare/watchController";

import { createCallMediaRuntime } from "./callMediaRuntime";
import type { CallMediaSession } from "./callMediaModel";

const SELF: StreamPeer = { accountId: "0", deviceId: "self" };
const AIKO: StreamPeer = { accountId: "1", deviceId: "d" };
const KENJI: StreamPeer = { accountId: "2", deviceId: "d" };

function state(key: string, peer: StreamPeer | null, track: "camera" | "screen"): MediaEntryState {
  return {
    key, peer, track, phase: "idle", session: 0, canvasVersion: 0, info: null, playing: false,
    size: null, notice: null, catchingUp: false, video: true, ended: null,
    stats: null,
  };
}

function registry() {
  const entries = new Map<string, MediaEntryState>();
  const wants: Array<{ key: string; ask: MediaAsk | null }> = [];
  const api: MediaRegistry = {
    async want(key, ask): Promise<MediaWantResult> {
      wants.push({ key, ask });
      if (ask === null) entries.set(key, { ...state(key, null, "camera"), phase: "idle" });
      else entries.set(key, { ...state(key, null, "camera"), phase: "watching",
        video: ask.encoding !== null });
      return { ok: true };
    },
    getState: (key) => entries.get(key) ?? state(key, null, "camera"),
    states: () => [...entries.values()],
    version: () => wants.length,
    subscribe: () => () => undefined,
    canvasOf: () => null,
    holdStage: () => () => undefined,
    stageShown: () => false,
    stopAll: async () => undefined,
    requestDraw: async () => undefined,
    sendStroke: () => undefined,
    requestControl: async () => undefined,
    sendControlInput: () => undefined,
    releaseControl: async () => undefined,
  };
  return { api, wants, entries };
}

function session(overrides: Partial<CallMediaSession> = {}): CallMediaSession {
  return {
    key: "account:join",
    requestKey: "account:request",
    ready: true,
    cancelled: false,
    mayShare: true,
    granted: false,
    requested: false,
    available: true,
    streams: [],
    kind: "group",
    self: SELF,
    participants: [SELF, AIKO, KENJI],
    current: () => true,
    ...overrides,
  };
}

function camera(peer: StreamPeer): AnnouncedStream {
  return { sharer: peer, track: "camera",
    info: { generation: "1", sound: false, encodings: [] } };
}

function screen(peer: StreamPeer, generation = "1"): AnnouncedStream {
  return { sharer: peer, track: "screen",
    info: { generation, sound: true, encodings: [] } };
}

function fixture(overrides: Partial<CallMediaSession> = {}) {
  const fake = registry();
  const start = vi.fn(async (_current: () => boolean, _call: { oneToOne: boolean }) => true);
  const stop = vi.fn(async () => undefined);
  const notify = vi.fn();
  const shared = { on: false };
  const runtime = createCallMediaRuntime({
    registry: fake.api, start, stop, cameraShared: () => shared.on,
    text: () => enCatalog.screenShare, notify, device: () => "desktop",
  });
  runtime.holdStage("account:request");
  runtime.setVisible(true);
  const base = session(overrides);
  const lease = runtime.enter(base);
  return { runtime, lease, session: base, ...fake, start, stop, notify, shared };
}

it("asks only the visible camera tiles, two of them main on a desktop", async () => {
  const f = fixture({ streams: [camera(AIKO), camera(KENJI)] });
  f.runtime.setTiles([
    { peer: AIKO, track: "camera", height: 480 },
    { peer: KENJI, track: "camera", height: 480 },
  ]);
  await settle();
  expect(f.wants.find(({ key }) => key === "1:d:camera")?.ask)
    .toEqual({ encoding: 0, maxTemporal: 1, maxHeight: 720 });
  expect(f.wants.find(({ key }) => key === "2:d:camera")?.ask)
    .toEqual({ encoding: 0, maxTemporal: 1, maxHeight: 720 });
  f.lease.release();
});

it("asks low for a short tile and main for a tall one", async () => {
  const f = fixture({ streams: [camera(AIKO), camera(KENJI)] });
  f.runtime.setTiles([
    { peer: AIKO, track: "camera", height: 180 },
    { peer: KENJI, track: "camera", height: 480 },
  ]);
  await settle();
  expect(f.wants.find(({ key }) => key === "1:d:camera")?.ask?.encoding).toBe(1);
  expect(f.wants.find(({ key }) => key === "2:d:camera")?.ask?.encoding).toBe(0);
  f.lease.release();
});

it("opens a DM's and a Space's screen on its own, with no Watch gate", async () => {
  const dm = fixture({ kind: "dm", participants: [SELF, AIKO], streams: [screen(AIKO)] });
  await settle();
  expect(dm.wants.some(({ key, ask }) => key === "1:d:screen" && ask !== null)).toBe(true);
  dm.lease.release();

  const space = fixture({ kind: "space", streams: [screen(AIKO)] });
  await settle();
  expect(space.wants.some(({ key, ask }) => key === "1:d:screen" && ask !== null)).toBe(true);
  expect(await space.runtime.watchScreen(AIKO)).toBe(true);
  space.runtime.stopScreen();
  expect(space.wants.at(-1)).toEqual({ key: "1:d:screen", ask: null });
  space.lease.release();
});

it("keeps the first of two screens and switches on Watch", async () => {
  const f = fixture({ kind: "dm", participants: [SELF, AIKO, KENJI],
    streams: [screen(AIKO, "1"), screen(KENJI, "2")] });
  await settle();
  expect(f.wants.filter(({ key, ask }) => key.endsWith(":screen") && ask !== null)
    .map(({ key }) => key)).toEqual(["1:d:screen"]);
  expect(await f.runtime.watchScreen(KENJI)).toBe(true);
  expect(f.wants.filter(({ key, ask }) => key.endsWith(":screen") && ask !== null)
    .map(({ key }) => key)).toContain("2:d:screen");
  f.lease.release();
});

it("only unpins on Escape, keeping the open screen's subscription", async () => {
  const f = fixture({ streams: [screen(AIKO)] });
  await settle();
  f.runtime.setPinned("1:d:screen");
  await settle();
  expect(f.runtime.getSnapshot().pinned).toBe("1:d:screen");
  f.runtime.clearFocus();
  expect(f.runtime.getSnapshot().pinned).toBeNull();
  expect(f.wants.filter(({ key, ask }) => key === "1:d:screen" && ask !== null)).toHaveLength(1);
  f.lease.release();
});

it("stops every subscription when the stage goes or the window hides", async () => {
  const f = fixture({ streams: [camera(AIKO)] });
  f.runtime.setTiles([{ peer: AIKO, track: "camera", height: 480 }]);
  await settle();
  expect(f.wants.some(({ key, ask }) => key === "1:d:camera" && ask !== null)).toBe(true);
  f.runtime.setVisible(false);
  expect(f.wants.at(-1)).toEqual({ key: "1:d:camera", ask: null });
  f.lease.release();
});

it("asks a camera announced while hidden once the page is visible again", async () => {
  const f = fixture();
  f.runtime.setTiles([{ peer: AIKO, track: "camera", height: 480 }]);
  f.runtime.setVisible(false);
  f.lease.update({ ...f.session, streams: [camera(AIKO)] });
  await settle();
  expect(f.wants.some(({ key, ask }) => key === "1:d:camera" && ask !== null)).toBe(false);
  f.runtime.setVisible(true);
  await settle();
  expect(f.wants.some(({ key, ask }) => key === "1:d:camera" && ask !== null)).toBe(true);
  f.lease.release();
});

it("gives the Canvas panel the call's one picture host and makes the classic view secondary", () => {
  const f = fixture();
  expect(f.runtime.hostState("account:request", "classic")).toBe("primary");
  const release = f.runtime.holdStage("account:request", "canvas");
  expect(f.runtime.hostState("account:request", "canvas")).toBe("primary");
  expect(f.runtime.hostState("account:request", "classic")).toBe("secondary");
  release();
  expect(f.runtime.hostState("account:request", "classic")).toBe("primary");
  f.lease.release();
});

it("consumes capture consent and stops the camera when the window hides", async () => {
  const f = fixture({ granted: true, requested: true, ready: false });
  f.lease.update({ ...f.session, ready: true, granted: true, requested: true });
  await settle();
  expect(f.start).toHaveBeenCalledTimes(1);
  expect(f.start.mock.calls[0]?.[1]).toEqual({ oneToOne: false });
  f.runtime.setVisible(false);
  expect(f.stop).toHaveBeenCalledTimes(1);
  f.lease.release();
});

it("brings the camera back with the app, in the same call only", async () => {
  const f = fixture({ granted: true });
  f.shared.on = true;
  f.runtime.setVisible(false);
  f.shared.on = false;
  f.runtime.setVisible(true);
  await settle();
  expect(f.start).toHaveBeenCalledTimes(1);
  expect(f.notify).not.toHaveBeenCalled();

  // Turned off by hand meanwhile: it stays off.
  f.shared.on = true;
  f.runtime.setVisible(false);
  await f.runtime.cameraOff();
  f.shared.on = false;
  f.runtime.setVisible(true);
  await settle();
  expect(f.start).toHaveBeenCalledTimes(1);

  // No right to send one any more: it says so instead.
  f.shared.on = true;
  f.runtime.setVisible(false);
  f.shared.on = false;
  f.lease.update({ ...f.session, mayShare: false });
  f.runtime.setVisible(true);
  await settle();
  expect(f.start).toHaveBeenCalledTimes(1);
  expect(f.notify).toHaveBeenCalledWith(expect.objectContaining({ key: "camera-background" }));

  // The call ended in the background: nothing opens.
  f.shared.on = true;
  f.runtime.setVisible(false);
  f.shared.on = false;
  f.lease.release();
  f.runtime.setVisible(true);
  await settle();
  expect(f.start).toHaveBeenCalledTimes(1);
});

it("tells why a screen watch ended once, while the stage shows", async () => {
  const f = fixture({ kind: "dm", participants: [SELF, AIKO], streams: [screen(AIKO)] });
  await settle();
  const key = "1:d:screen";
  const ws = f.entries.get(key)!;
  f.entries.set(key, { ...ws, phase: "idle", playing: false,
    ended: { peer: AIKO, track: "screen", reason: "full", seq: 3 } });
  f.lease.update(f.session);
  await settle();
  expect(f.notify).toHaveBeenCalledWith(expect.objectContaining({
    title: enCatalog.screenShare.watchEnded("full"),
    key: expect.stringContaining("watch-ended:full"),
  }));
  // The watch asks again on its own and is refused again: the tile says why, no second toast.
  const told = f.notify.mock.calls.length;
  f.entries.set(key, { ...ws, phase: "idle", playing: false,
    ended: { peer: AIKO, track: "screen", reason: "full", seq: 4 } });
  f.lease.update(f.session);
  await settle();
  expect(f.notify).toHaveBeenCalledTimes(told);
  f.lease.release();
});

it("asks once per screen generation inside the hidden grace", () => {
  const f = fixture({ streams: [screen(AIKO)] });
  f.lease.update({ ...f.session, streams: [] });
  f.lease.update(f.session);
  expect(f.wants).toHaveLength(1);
  f.lease.update({ ...f.session, streams: [screen(AIKO, "2")] });
  expect(f.wants).toHaveLength(2);
  f.lease.release();
});

it("retries a failed screen once per press", () => {
  const f = fixture({ streams: [screen(AIKO)] });
  const key = "1:d:screen";
  f.entries.set(key, { ...state(key, AIKO, "screen"),
    ended: { peer: AIKO, track: "screen", reason: "unavailable", seq: 1 } });
  f.lease.update(f.session);
  expect(f.wants).toHaveLength(1);
  f.runtime.retryWatch(key);
  f.runtime.retryWatch(key);
  expect(f.wants).toHaveLength(2);
  f.lease.release();
});
