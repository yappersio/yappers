import { expect, it, vi } from "vitest";
import { enCatalog } from "../../../i18n/catalogs/en";
import { createCallMediaRuntime } from "../../calls/callMediaRuntime";
import type { AnnouncedStream } from "../../../bridge/screenShareBridge";
import type { WatchController, WatchState } from "../../screenShare/watchController";
import { IDLE_DM_CALL_STATE } from "./dmCallModel";
import { createDmCallStore } from "./dmCallStore";
import { bindDmCallMedia } from "./useDmVideoIntent";
import { settle } from "../../../test/settle";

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
  const watches: WatchController[] = [];
  let active = 0, maximum = 0;
  const released = vi.fn(), subscribe = store.subscribe;
  vi.spyOn(store, "subscribe").mockImplementation(listener => {
    const unsubscribe = subscribe(listener);
    return () => { released(); unsubscribe(); };
  });
  const controller = () => {
    let state = { phase: "idle", sharer: null, ended: null } as WatchState;
    const listeners = new Set<() => void>();
    const watch = {
      getState: () => state, subscribe: (listener: () => void) => {
        listeners.add(listener); return () => listeners.delete(listener);
      },
      watch: vi.fn(async (peer) => {
        if (state.phase === "idle") maximum = Math.max(maximum, ++active);
        state = { ...state, phase: "watching", sharer: peer };
        return { ok: true as const };
      }),
      stop: vi.fn(async () => {
        if (state.phase !== "idle") active--;
        state = { ...state, phase: "idle", sharer: null };
      }),
      drained: async () => {},
    } as unknown as WatchController;
    watches.push(watch);
    return watch;
  };
  const screen = controller(), start = vi.fn(async (_current: () => boolean) => true);
  const stop = vi.fn(async () => {});
  const runtime = createCallMediaRuntime({ camera: controller, screen, start, stop,
    cameraShared: () => start.mock.calls.length > stop.mock.calls.length,
    text: () => enCatalog.screenShare, notify: vi.fn() });
  const facts = () => ({ streams, available, visible });
  // The call stage shows, as `useCallMediaStage` holds it.
  let releaseStage = runtime.holdStage("a:dm:c");
  let binding = bindDmCallMedia(store, runtime, facts);
  return { store, state, runtime, start, stop, watches, screen, released,
    receivers: () => ({ active, maximum }),
    hideStage() { releaseStage(); },
    showStage() { releaseStage = runtime.holdStage("a:dm:c"); },
    connect() { store.setState({ state: { ...store.getState().state,
      call: { ...store.getState().state.call!, phase: "in_call" } } }); },
    refresh() { binding.update(); },
    remount() { binding.stop(); binding = bindDmCallMedia(store, runtime, facts); },
    visibility(value: boolean) { visible = value; binding.update(); },
    capability(value: boolean | null) { available = value; binding.update(); },
    source(source: "camera" | "screen", generation = "1") {
      streams = [{ sharer: { accountId: "d", deviceId: "device" },
        track: source, info: { generation, sound: false, encodings: [] } }] as AnnouncedStream[];
      binding.update(); return streams[0]!.sharer;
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
  if (exit === "failed") f.start.mockResolvedValue(false);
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
  expect(f.start).toHaveBeenCalledTimes(exit === "unknown" ? 1 : expected);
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
  expect(f.released).toHaveBeenCalledTimes(1);
});

it("migrates camera/screen/camera through one owner and decoder, no renewed grant", async () => {
  const f = fixture();
  f.source("camera"); f.connect(); await settle();
  const first = f.runtime.getSnapshot().cameras[0]!;
  expect(f.runtime.getSnapshot().cameras).toHaveLength(1);
  const peer = f.source("screen", "2"); await settle();
  expect(await f.runtime.watchScreen(peer)).toBe(true);
  expect(first.controller.stop).toHaveBeenCalled();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(0);
  expect(f.screen.watch).toHaveBeenCalledTimes(1);
  f.source("camera", "3"); await settle();
  expect(f.runtime.getSnapshot().mode).toBe("cameras");
  expect(f.screen.stop).toHaveBeenCalled();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(1);
  expect(f.start).toHaveBeenCalledTimes(1);
  f.hideStage(); await settle();
  expect(f.receivers().active).toBe(0);
  expect(f.stop).not.toHaveBeenCalled();
  f.showStage(); await settle();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(1);
  expect(f.start).toHaveBeenCalledTimes(1);
  f.dispose(); await settle();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(0);
  expect(f.receivers()).toEqual({ active: 0, maximum: 1 });
  for (const watch of f.watches) expect(watch.stop).toHaveBeenCalled();
  f.dispose(); expect(f.released).toHaveBeenCalledTimes(1);
  expect(await f.runtime.watchScreen(peer)).toBe(false);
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

it.each([["outgoing", true], ["incoming", true], ["incoming", false]] as const)(
  "preserves %s consent across owner restart, granted=%s", async (direction, granted) => {
  const f = fixture();
  const state = { ...f.state, cameraOnAccept: granted,
    call: { ...f.state.call, direction,
      phase: granted ? "connecting" as const : "ringing" as const } };
  f.store.setState({ state });
  f.visibility(false);
  f.store.getState().activateAccount("a");
  f.store.setState({ state });
  f.visibility(true);
  if (!granted) f.store.setState({ state: { ...state, cameraOnAccept: true,
    call: { ...state.call, phase: "connecting" } } });
  f.connect(); await settle();
  expect(f.start).toHaveBeenCalledTimes(granted ? 0 : 1);
  f.dispose();
});
