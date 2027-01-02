import { expect, it, vi } from "vitest";
import { enCatalog } from "../../../i18n/catalogs/en";
import { createCallMediaRuntime } from "../../calls/callMediaRuntime";
import type { AnnouncedStream } from "../../../bridge/screenShareBridge";
import type { MediaAsk, MediaEntryState, MediaRegistry } from "../../screenShare/watchController";
import { IDLE_DM_CALL_STATE } from "./dmCallModel";
import { createDmCallStore } from "./dmCallStore";
import { bindDmCallMedia } from "./useDmVideoIntent";
import { settle } from "../../../test/settle";

function fakeRegistry() {
  const wants: Array<{ key: string; ask: MediaAsk | null }> = [];
  const entries = new Map<string, MediaEntryState>();
  const api: MediaRegistry = {
    want: async (key, ask) => {
      wants.push({ key, ask });
      entries.set(key, { ...({ key, peer: null, track: "camera", phase: "watching", session: 0,
        canvasVersion: 0, info: null, playing: false, size: null, notice: null,
        catchingUp: false, video: true, ended: null, stats: null } as MediaEntryState),
        phase: ask === null ? "idle" : "watching" });
      return { ok: true };
    },
    getState: (key) => entries.get(key) ?? ({ key, peer: null, track: "camera", phase: "idle", session: 0,
      canvasVersion: 0, info: null, playing: false, size: null, notice: null,
      catchingUp: false, video: true, ended: null, stats: null }) as MediaEntryState,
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

function fixture() {
  const store = createDmCallStore();
  store.getState().activateAccount("a");
  const call = { callId: "c", peerAccountId: "d", video: true,
    direction: "outgoing" as const, phase: "ringing" as const,
    startedAtMs: 1, connectedAtMs: null, peerRinging: false };
  const state = { ...IDLE_DM_CALL_STATE, call };
  store.setState({ state });
  let available: boolean | null = true, visible = true;
  let streams: AnnouncedStream[] = [];
  const registry = fakeRegistry();
  const start = vi.fn(async (_current: () => boolean) => true);
  const camera = { failed: false };
  const stop = vi.fn(async () => undefined);
  const runtime = createCallMediaRuntime({ registry: registry.api, start, stop,
    cameraShared: () => !camera.failed && start.mock.calls.length > stop.mock.calls.length,
    text: () => enCatalog.screenShare, notify: vi.fn(), device: () => "desktop" });
  const facts = () => ({ streams, available, visible });
  let releaseStage = runtime.holdStage("a:dm:c");
  let binding = bindDmCallMedia(store, runtime, facts);
  return { store, state, runtime, camera, start, stop, registry,
    hideStage() { releaseStage(); },
    showStage() { releaseStage = runtime.holdStage("a:dm:c"); },
    connect() { store.setState({ state: { ...store.getState().state,
      call: { ...store.getState().state.call!, phase: "in_call" } } }); },
    refresh() { binding.update(); },
    remount() { binding.stop(); binding = bindDmCallMedia(store, runtime, facts); },
    visibility(value: boolean) { visible = value; binding.update(); },
    capability(value: boolean | null) { available = value; binding.update(); },
    source(source: "camera" | "screen" | "both", generation = "1") {
      const peer = { accountId: "d", deviceId: "device" };
      streams = (source === "both" ? ["camera", "screen"] as const : [source]).map(track => ({
        sharer: peer, track, info: { generation, sound: track === "screen", encodings: [] },
      }));
      binding.update(); return peer;
    },
    dispose() { binding.stop(); },
  };
}

it.each([true, false])("incoming video requires disclosed-video accept: %s", async shown => {
  const f = fixture();
  f.store.setState({ state: { ...f.state, call: { ...f.state.call, direction: "incoming" } } });
  f.store.setState({ state: { ...f.store.getState().state, cameraOnAccept: shown } });
  f.connect(); await settle();
  expect(f.start).toHaveBeenCalledTimes(shown ? 1 : 0);
  f.store.setState({ state: { ...f.store.getState().state, cameraOnAccept: true } });
  await settle();
  expect(f.start).toHaveBeenCalledTimes(shown ? 1 : 0);
  f.dispose();
});

it.each(["off", "failed", "unavailable", "unknown", "voice", "cancel", "hangUp", "background",
  "account", "remount"])("consumes local camera intent: %s", async exit => {
  const f = fixture();
  if (exit === "failed") { f.start.mockResolvedValue(false); f.camera.failed = true; }
  if (exit === "unavailable") f.capability(false);
  if (exit === "unknown") f.capability(null);
  if (exit === "voice") {
    f.store.setState({ state: { ...f.state, call: { ...f.state.call, video: false } } });
  }
  if (exit === "cancel") {
    f.store.getState().beginOutgoing("d"); f.store.getState().cancelOutgoing();
  }
  if (exit === "hangUp") f.store.getState().begin("hangUp");
  f.connect(); await settle();
  const expected = ["voice", "cancel", "hangUp", "unavailable", "unknown"].includes(exit) ? 0 : 1;
  expect(f.start).toHaveBeenCalledTimes(expected);
  if (exit === "off") await f.runtime.cameraOff();
  if (exit === "background") { f.visibility(false); f.visibility(true); }
  if (exit === "account") {
    f.store.getState().activateAccount("b"); f.store.getState().activateAccount("a");
    f.store.setState({ state: { ...f.state, call: { ...f.state.call, phase: "in_call" } } });
  }
  if (exit === "remount") f.remount();
  if (exit === "failed") { f.visibility(false); f.visibility(true); }
  f.capability(true); f.refresh(); await settle();
  // The background only pauses the camera: it comes back with the app.
  const resumed = exit === "background" ? 2 : expected;
  expect(f.start).toHaveBeenCalledTimes(exit === "unknown" ? 1 : resumed);
  f.dispose(); await settle();
});

it.each(["call end", "hangUp", "decline", "teardown", "lock", "screen picker"])(
  "invalidates pending permission immediately on %s", async exit => {
  const f = fixture();
  let allow!: (granted: boolean) => void;
  const permission = new Promise<boolean>(resolve => { allow = resolve; });
  f.start.mockImplementation(() => permission);
  f.connect(); await settle();
  const current = f.start.mock.calls[0]![0];
  expect(current()).toBe(true);
  f.refresh(); expect(current()).toBe(true);
  if (exit === "call end") f.store.setState({ state: IDLE_DM_CALL_STATE });
  else if (exit === "hangUp" || exit === "decline") f.store.getState().begin(exit);
  else if (exit === "teardown") f.dispose();
  else if (exit === "lock") f.visibility(false);
  else await f.runtime.cameraOff();
  expect(current()).toBe(false);
  expect(f.stop).toHaveBeenCalledTimes(1);
  allow(false); await permission;
  f.dispose(); await settle();
  expect(f.stop).toHaveBeenCalledTimes(1);
});

it("opens the DM screen on its own and keeps it across camera updates", async () => {
  const f = fixture();
  f.source("camera"); f.connect(); await settle();
  const peer = f.source("screen", "2");
  await settle();
  expect(f.registry.wants.some(({ key, ask }) => key === "d:device:screen" && ask !== null))
    .toBe(true);
  f.source("both", "3"); await settle();
  expect(f.registry.wants.some(({ key, ask }) => key === "d:device:screen" && ask !== null))
    .toBe(true);
  f.hideStage(); await settle();
  expect(f.registry.wants.at(-1)).toEqual({ key: "d:device:screen", ask: null });
  f.showStage(); await settle();
  // Once when it was announced, once as its stream began again (generation 3), once as the stage came back.
  expect(f.registry.wants.filter(({ key, ask }) => key === "d:device:screen" && ask !== null))
    .toHaveLength(3);
  expect(await f.runtime.watchScreen(peer)).toBe(true);
  f.dispose(); await settle();
});

it("accepts manual camera on in a voice call, without rearming its original grant", async () => {
  const f = fixture();
  f.store.setState({ state: { ...f.state, call: { ...f.state.call, video: false } } });
  f.connect(); await settle();
  expect(f.start).not.toHaveBeenCalled();
  f.runtime.cameraOn(); await settle();
  expect(f.start).toHaveBeenCalledTimes(1);
  await f.runtime.cameraOff(); f.refresh(); await settle();
  expect(f.start).toHaveBeenCalledTimes(1);
  f.dispose();
});

it.each(["incoming", "outgoing"] as const)("keeps a connected %s camera off", async direction => {
  const f = fixture();
  f.dispose();
  f.store.setState({ state: { ...f.state, cameraOnAccept: true,
    call: { ...f.state.call, phase: "in_call", direction } } });
  f.remount(); await settle();
  expect(f.start).not.toHaveBeenCalled();
  f.dispose();
});

it("waits for the native answer's permission before the camera starts", async () => {
  const f = fixture();
  f.store.setState({ state: { ...f.state, cameraOnAccept: true, permissionPending: true,
    call: { ...f.state.call, direction: "incoming", phase: "connecting" } } });
  f.refresh(); await settle();
  f.connect(); await settle();
  expect(f.start).not.toHaveBeenCalled();
  f.store.setState({ state: { ...f.store.getState().state, permissionPending: false } });
  await settle();
  expect(f.start).toHaveBeenCalledTimes(1);
  f.dispose();
});

it("clears consumed consent on call end and grants only the next explicit video call", async () => {
  const f = fixture();
  f.connect(); await settle();
  await f.runtime.cameraOff();
  f.store.setState({ state: IDLE_DM_CALL_STATE });
  f.store.setState({ state: { ...f.state, call: { ...f.state.call, callId: "next" } } });
  f.connect(); await settle();
  expect(f.start).toHaveBeenCalledTimes(2);
  f.dispose();
});
