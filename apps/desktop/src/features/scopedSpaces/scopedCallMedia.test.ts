import { afterEach, expect, it, vi } from "vitest";
import { createScopedVoiceStore } from "./scopedVoiceStore";
import { DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE as shortcuts } from "./scopedVoiceKeyBinding";
import { bindScopedCallMedia } from "./scopedCallMedia";
import { createCallMediaRuntime } from "../calls/callMediaRuntime";
import type { CallMediaSession } from "../calls/callMediaModel";
import { enCatalog } from "../../i18n/catalogs/en";
import { dmCallStore } from "../messages/calls/dmCallStore";
import { IDLE_DM_CALL_STATE } from "../messages/calls/dmCallModel";
import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import type { AnnouncedStream } from "../../bridge/screenShareBridge";
import type { WatchController, WatchState } from "../screenShare/watchController";
import { settle } from "../../test/settle";

function fixture() {
  const store = createScopedVoiceStore();
  store.getState().activateAccount("a", shortcuts);
  const voice: ScopedVoiceState = { channel: { spaceId: "s", channelId: "v", joinId: "1".repeat(32),
    muted: false, deafened: false, video: false, canShare: true }, mediaActive: true,
    mediaError: null, deviceState: "ready", pushToTalk: false,
    transmitHeld: false, inputDeviceId: null, outputDeviceId: null, aiNoiseSuppression: true,
    inputSensitivity: 0, call: { forwarded: false, relayingFor: 0, notice: null } };
  store.setState({ voice });
  const start = vi.fn(async (_current: () => boolean) => true), stop = vi.fn(async () => {});
  const listeners = new Set<() => void>();
  const screen = { getState: () => ({ phase: "idle", sharer: null }),
    subscribe: (changed: () => void) => {
      listeners.add(changed); return () => { listeners.delete(changed); };
    },
    stop: vi.fn(async () => {}), drained: async () => {} } as unknown as WatchController;
  type Slot = { controller: WatchController; active: boolean; listeners: Set<() => void> };
  const controllers: Slot[] = [];
  const camera = () => {
    const slot = { controller: null as unknown as WatchController,
      active: false, listeners: new Set<() => void>() };
    slot.controller = {
      getState: () => ({ phase: slot.active ? "watching" : "idle", sharer: null } as WatchState),
      subscribe: (listener: () => void) => {
        slot.listeners.add(listener); return () => { slot.listeners.delete(listener); };
      },
      watch: vi.fn(async () => { slot.active = true; return { ok: true as const }; }),
      stop: vi.fn(async () => { slot.active = false; }), drained: async () => {},
    } as unknown as WatchController;
    controllers.push(slot); return slot.controller;
  };
  const notify = vi.fn();
  const runtime = createCallMediaRuntime({ camera, screen, start, stop,
    cameraShared: () => start.mock.calls.length > stop.mock.calls.length,
    text: () => enCatalog.screenShare, notify });
  // Every session this binding hands the shared runtime, as the stage receives it.
  const entered: CallMediaSession[] = [];
  const enter = runtime.enter.bind(runtime);
  runtime.enter = session => { entered.push(session); return enter(session); };
  let streams: AnnouncedStream[] = [];
  let visible = true, available = true;
  const publish = vi.fn(async (_join: string, on: boolean): Promise<ScopedVoiceState> => {
    const current = store.getState().voice!;
    return { ...current, channel: { ...current.channel!, video: on } };
  });
  const binding = bindScopedCallMedia(store, runtime, () => ({ visible, available,
    streams, participants: streams.map(stream => stream.sharer), cap: 4 }), publish);
  const requestKey = `a:voice:${voice.channel!.joinId}`;
  // The call stage shows, as `useCallMediaStage` holds it.
  runtime.holdStage(requestKey);
  return { store, voice, runtime, start, stop, screen, publish, notify, binding, requestKey,
    controllers, listeners, entered,
    remote() {
      streams = [{ sharer: { accountId: "remote", deviceId: "device" },
        info: { source: "camera", generation: "1" } }] as AnnouncedStream[];
      binding.update();
    },
    grant() {
      store.setState({ cameraJoinId: voice.channel!.joinId,
        voice: { ...voice, channel: { ...voice.channel!, video: true } } });
      runtime.requestCamera(requestKey);
    },
    visible(value: boolean) { visible = value; binding.update(); },
    available(value: boolean) { available = value; binding.update(); },
    async dispose() { binding.stop(); await runtime.cameraOff(); await settle(); },
  };
}
afterEach(() => dmCallStore.setState({ state: IDLE_DM_CALL_STATE }));

it("Join is camera off; a camera join starts once despite duplicate readiness", async () => {
  const f = fixture(); await settle();
  expect(f.start).not.toHaveBeenCalled();
  f.grant(); await settle();
  f.runtime.requestCamera(f.requestKey); f.binding.update(); await settle();
  expect(f.start).toHaveBeenCalledTimes(1);
  expect(f.publish).toHaveBeenCalledWith(f.voice.channel!.joinId, true);
  await f.dispose();
  expect(f.publish).toHaveBeenLastCalledWith(f.voice.channel!.joinId, false);
});

const EXITS = ["permission", "capability", "background", "leave"];
it.each(EXITS)("keeps voice and consumes camera consent on %s", async exit => {
  const f = fixture();
  if (exit === "permission") f.publish.mockImplementation(async (_join, on) => {
    if (on) throw new Error("stream standing lost"); return f.voice;
  });
  if (exit === "capability") f.available(false);
  f.grant(); await settle();
  if (exit === "background") { f.visible(false); f.visible(true); }
  if (exit === "leave") f.store.getState().begin("leave");
  await settle();
  expect(f.store.getState().voice?.channel?.joinId).toBe(f.voice.channel!.joinId);
  const starts = exit === "permission" || exit === "capability" ? 0 : 1;
  expect(f.start).toHaveBeenCalledTimes(starts);
  f.binding.update(); await settle();
  expect(f.start).toHaveBeenCalledTimes(starts);
  await f.dispose();
});

it("never changes another join from a late camera completion", async () => {
  const f = fixture(); let finish!: (on: boolean) => void;
  f.start.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
  f.grant(); await settle();
  const valid = f.start.mock.calls[0]![0];
  f.store.setState({ cameraJoinId: null, voice: { ...f.voice,
    channel: { ...f.voice.channel!, joinId: "2".repeat(32) } } });
  expect(valid()).toBe(false);
  finish(false); await settle();
  expect(f.start).toHaveBeenCalledTimes(1);
  const camerasOn = f.publish.mock.calls.filter(([, on]) => on);
  expect(camerasOn.every(([join]) => join === "1".repeat(32))).toBe(true);
  await f.dispose();
});

it("speaking keeps media subscriptions; an unaccepted DM ring keeps Space media", async () => {
  const f = fixture(); f.grant(); await settle();
  const stops = vi.mocked(f.screen.stop).mock.calls.length;
  for (let i = 0; i < 50; i++) {
    f.store.getState().setSpeakers({ spaceId: "s", channelId: "v", speakers: [] });
  }
  expect(vi.mocked(f.screen.stop).mock.calls).toHaveLength(stops);
  dmCallStore.setState({ state: { ...IDLE_DM_CALL_STATE, call: {
    callId: "incoming", peerAccountId: "peer", video: true, direction: "incoming", phase: "ringing",
    startedAtMs: 1, connectedAtMs: null, peerRinging: false } } });
  f.binding.update(); await settle();
  expect(f.listeners.size).toBe(1);
  expect(f.stop).not.toHaveBeenCalled();
  await f.dispose();
});

it("clears a restored camera hint without a local grant and keeps the voice join", async () => {
  const f = fixture();
  const joinId = "2".repeat(32);
  f.store.setState({ voice: { ...f.voice,
    channel: { ...f.voice.channel!, joinId, video: true } } });
  await settle();
  expect(f.start).not.toHaveBeenCalled();
  expect(f.publish).toHaveBeenCalledWith(joinId, false);
  expect(f.store.getState().voice?.channel?.joinId).toBe(joinId);
  await f.dispose();
});

it("a camera join completed while hidden clears its pending hint without capture", async () => {
  const f = fixture(); f.visible(false); f.grant(); await settle();
  expect(f.start).not.toHaveBeenCalled();
  expect(f.publish).toHaveBeenCalledWith(f.voice.channel!.joinId, false);
  f.visible(true); await settle();
  expect(f.start).not.toHaveBeenCalled();
  await f.dispose();
});

it("opens a Space call's remote camera with no prepare step", async () => {
  const f = fixture(); f.remote(); await settle();
  expect(f.entered.at(-1)).not.toHaveProperty("prepareReception");
  expect(f.runtime.getSnapshot().mode).toBe("cameras");
  expect(f.runtime.getSnapshot().cameras.map(camera => camera.reason)).toEqual([null]);
  expect(f.controllers).toHaveLength(1);
  expect(f.controllers[0]?.controller.watch).toHaveBeenCalledTimes(1);
  await f.dispose();
});

it("reuses one scoped owner across joins, releasing controllers and listeners", async () => {
  const f = fixture(); f.remote(); await settle();
  expect(f.controllers[0]?.active).toBe(true);
  f.runtime.holdStage(`a:voice:${"2".repeat(32)}`);
  f.store.setState({ voice: { ...f.voice,
    channel: { ...f.voice.channel!, joinId: "2".repeat(32) } } });
  await settle();
  expect(f.controllers.map(slot => slot.active)).toEqual([false, true]);
  expect(f.controllers[0]?.listeners.size).toBe(0);
  expect(f.listeners.size).toBe(1);
  await f.dispose(); await f.dispose();
  expect(f.controllers.every(slot => !slot.active && slot.listeners.size === 0)).toBe(true);
  expect(f.listeners.size).toBe(0);
});
