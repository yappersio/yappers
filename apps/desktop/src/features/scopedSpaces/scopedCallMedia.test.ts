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
  const start = vi.fn(async (_current: () => boolean, _call: { oneToOne: boolean }) => true),
    stop = vi.fn(async () => {});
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
  const visible = true, available = true;
  const binding = bindScopedCallMedia(store, runtime, () => ({ visible, available,
    streams, participants: streams.map(stream => stream.sharer), cap: 4 }));
  const requestKey = `a:voice:${voice.channel!.joinId}`;
  // The call stage shows, as `useCallMediaStage` holds it.
  runtime.holdStage(requestKey);
  return { store, voice, runtime, start, stop, screen, notify, binding, requestKey,
    controllers, listeners, entered,
    remote() {
      streams = [{ sharer: { accountId: "remote", deviceId: "device" },
        track: "camera", info: { generation: "1", sound: false, encodings: [] } }] as AnnouncedStream[];
      binding.update();
    },
    async dispose() { binding.stop(); await runtime.cameraOff(); await settle(); },
  };
}
afterEach(() => dmCallStore.setState({ state: IDLE_DM_CALL_STATE }));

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
