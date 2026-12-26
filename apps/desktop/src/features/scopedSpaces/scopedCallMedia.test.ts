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
import type { MediaAsk, MediaEntryState, MediaRegistry } from "../screenShare/watchController";
import { settle } from "../../test/settle";

function fakeRegistry() {
  const wants: Array<{ key: string; ask: MediaAsk | null }> = [];
  const api: MediaRegistry = {
    want: async (key, ask) => { wants.push({ key, ask }); return { ok: true }; },
    getState: (key) => ({ key, peer: null, track: "camera", phase: "idle", session: 0,
      canvasVersion: 0, info: null, playing: false, size: null, notice: null,
      catchingUp: false, video: true, ended: null, stats: null }) as MediaEntryState,
    states: () => [],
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
  return { api, wants };
}

function fixture() {
  const store = createScopedVoiceStore();
  store.getState().activateAccount("a", shortcuts);
  const voice: ScopedVoiceState = { channel: { spaceId: "s", channelId: "v", joinId: "1".repeat(32),
    muted: false, deafened: false, video: false, canShare: true }, mediaActive: true,
    mediaError: null, deviceState: "ready", pushToTalk: false,
    transmitHeld: false, inputDeviceId: null, outputDeviceId: null, aiNoiseSuppression: true,
    inputSensitivity: 0,
    systemEcho: null, call: { forwarded: false, relayingFor: 0, notice: null } };
  store.setState({ voice });
  const start = vi.fn(async (_current: () => boolean, _call: { oneToOne: boolean }) => true),
    stop = vi.fn(async () => undefined);
  const registry = fakeRegistry();
  const runtime = createCallMediaRuntime({ registry: registry.api, start, stop,
    cameraShared: () => false, text: () => enCatalog.screenShare, notify: vi.fn(),
    device: () => "desktop" });
  // Every session this binding hands the shared runtime, as the stage receives it.
  const entered: CallMediaSession[] = [];
  const enter = runtime.enter.bind(runtime);
  runtime.enter = session => { entered.push(session); return enter(session); };
  let streams: AnnouncedStream[] = [];
  const visible = true, available = true;
  const binding = bindScopedCallMedia(store, runtime, () => ({ visible, available,
    streams, participants: [{ accountId: "a", deviceId: "self" },
      ...streams.map(stream => stream.sharer)], kind: "space",
    self: { accountId: "a", deviceId: "self" } }));
  const requestKey = `a:voice:${voice.channel!.joinId}`;
  runtime.holdStage(requestKey);
  return { store, voice, runtime, start, stop, registry, binding, requestKey, entered,
    remote() {
      const peer = { accountId: "remote", deviceId: "device" };
      streams = [{ sharer: peer,
        track: "camera", info: { generation: "1", sound: false, encodings: [] } }];
      binding.update();
      return peer;
    },
    async dispose() { binding.stop(); await runtime.cameraOff(); await settle(); },
  };
}
afterEach(() => dmCallStore.setState({ state: IDLE_DM_CALL_STATE }));

it("opens a Space call's remote camera with no prepare step", async () => {
  const f = fixture(); const peer = f.remote();
  f.runtime.setTiles([{ peer, track: "camera", height: 480 }]);
  await settle();
  expect(f.entered.at(-1)?.kind).toBe("space");
  expect(f.registry.wants.some(({ key, ask }) => key === "remote:device:camera" && ask !== null))
    .toBe(true);
  await f.dispose();
});

it("releases every subscription when the binding stops", async () => {
  const f = fixture(); const peer = f.remote();
  f.runtime.setTiles([{ peer, track: "camera", height: 480 }]);
  await settle();
  const before = f.registry.wants.length;
  await f.dispose();
  expect(f.registry.wants.length).toBeGreaterThan(before);
  expect(f.registry.wants.at(-1)?.ask).toBeNull();
  expect(f.runtime.getSnapshot().watchedScreen).toBeNull();
});
