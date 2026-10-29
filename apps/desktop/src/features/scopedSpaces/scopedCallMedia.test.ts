import { afterEach, expect, it, vi } from "vitest";
import { createScopedVoiceStore } from "./scopedVoiceStore";
import { DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE as shortcuts } from "./scopedVoiceKeyBinding";
import { bindScopedCallMedia } from "./scopedCallMedia";
import { createCallMediaRuntime } from "../calls/callMediaRuntime";
import { enCatalog } from "../../i18n/catalogs/en";
import { dmCallStore } from "../messages/calls/dmCallStore";
import { IDLE_DM_CALL_STATE } from "../messages/calls/dmCallModel";
import type { ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import type { WatchController } from "../screenShare/watchController";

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
  const screen = { getState: () => ({ phase: "idle", sharer: null }), stop: vi.fn(async () => {}),
    drained: async () => {} } as unknown as WatchController;
  const notify = vi.fn();
  const runtime = createCallMediaRuntime({ camera: () => { throw new Error("No remote stream announced"); },
    screen, start, stop, text: () => enCatalog.screenShare, notify });
  let visible = true, available = true;
  const publish = vi.fn(async (join: string, on: boolean): Promise<ScopedVoiceState> => {
    const current = store.getState().voice!;
    return { ...current, channel: { ...current.channel!, video: on } };
  });
  const binding = bindScopedCallMedia(store, runtime, () => ({ visible, available,
    streams: [], participants: [], cap: 4 }), publish, vi.fn(async () => {}));
  const requestKey = `a:voice:${voice.channel!.joinId}`;
  return { store, voice, runtime, start, stop, screen, publish, notify, binding, requestKey,
    grant() {
      store.setState({ cameraJoinId: voice.channel!.joinId,
        voice: { ...voice, channel: { ...voice.channel!, video: true } } });
      runtime.requestCamera(requestKey);
    },
    visible(value: boolean) { visible = value; binding.update(); },
    available(value: boolean) { available = value; binding.update(); },
    async dispose() { binding.stop(); await runtime.cameraOff(); await runtime.settled(); },
  };
}
async function settle(f: ReturnType<typeof fixture>) {
  let pending: Promise<void>;
  do { pending = f.runtime.settled(); await pending; } while (pending !== f.runtime.settled());
  await Promise.resolve();
}
afterEach(() => dmCallStore.setState({ state: IDLE_DM_CALL_STATE }));

it("ordinary Join is camera off; explicit camera join starts once even with duplicate readiness", async () => {
  const f = fixture(); await settle(f);
  expect(f.start).not.toHaveBeenCalled();
  f.grant(); await settle(f);
  f.runtime.requestCamera(f.requestKey); f.binding.update(); await settle(f);
  expect(f.start).toHaveBeenCalledTimes(1);
  expect(f.publish).toHaveBeenCalledWith(f.voice.channel!.joinId, true);
  await f.dispose();
  expect(f.publish).toHaveBeenLastCalledWith(f.voice.channel!.joinId, false);
});

it.each(["permission", "capability", "background", "leave"])("keeps voice and consumes camera consent on %s", async exit => {
  const f = fixture();
  if (exit === "permission") f.publish.mockImplementation(async (_join, on) => {
    if (on) throw new Error("stream standing lost"); return f.voice;
  });
  if (exit === "capability") f.available(false);
  f.grant(); await settle(f);
  if (exit === "background") { f.visible(false); f.visible(true); }
  if (exit === "leave") f.store.getState().begin("leave");
  await settle(f);
  expect(f.store.getState().voice?.channel?.joinId).toBe(f.voice.channel!.joinId);
  const starts = exit === "permission" || exit === "capability" ? 0 : 1;
  expect(f.start).toHaveBeenCalledTimes(starts);
  f.binding.update(); await settle(f);
  expect(f.start).toHaveBeenCalledTimes(starts);
  await f.dispose();
});

it("never changes another join from a late camera completion", async () => {
  const f = fixture(); let finish!: (on: boolean) => void;
  f.start.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
  f.grant(); await settle(f);
  const valid = f.start.mock.calls[0]![0];
  f.store.setState({ cameraJoinId: null, voice: { ...f.voice,
    channel: { ...f.voice.channel!, joinId: "2".repeat(32) } } });
  expect(valid()).toBe(false);
  finish(false); await settle(f);
  expect(f.start).toHaveBeenCalledTimes(1);
  expect(f.publish.mock.calls.filter(([, on]) => on).every(([join]) => join === "1".repeat(32))).toBe(true);
  await f.dispose();
});

it("speaking updates do not resubscribe media, and an unaccepted DM ring keeps Space media", async () => {
  const f = fixture(); f.grant(); await settle(f);
  const stops = vi.mocked(f.screen.stop).mock.calls.length;
  for (let i = 0; i < 50; i++) f.store.getState().setSpeakers({ spaceId: "s", channelId: "v", speakers: [] });
  expect(vi.mocked(f.screen.stop).mock.calls).toHaveLength(stops);
  dmCallStore.setState({ state: { ...IDLE_DM_CALL_STATE, call: {
    callId: "incoming", peerAccountId: "peer", video: true, direction: "incoming", phase: "ringing",
    startedAtMs: 1, connectedAtMs: null, peerRinging: false } } });
  f.binding.update(); await settle(f);
  expect(f.runtime.active()).toBe(true);
  expect(f.stop).not.toHaveBeenCalled();
  await f.dispose();
});

it("clears a restored camera hint without a local grant and keeps the voice participation", async () => {
  const f = fixture();
  const joinId = "2".repeat(32);
  f.store.setState({ voice: { ...f.voice, channel: { ...f.voice.channel!, joinId, video: true } } });
  await settle(f);
  expect(f.start).not.toHaveBeenCalled();
  expect(f.publish).toHaveBeenCalledWith(joinId, false);
  expect(f.store.getState().voice?.channel?.joinId).toBe(joinId);
  await f.dispose();
});

it("a camera join completed while hidden clears its pending hint without capture", async () => {
  const f = fixture(); f.visible(false); f.grant(); await settle(f);
  expect(f.start).not.toHaveBeenCalled();
  expect(f.publish).toHaveBeenCalledWith(f.voice.channel!.joinId, false);
  f.visible(true); await settle(f);
  expect(f.start).not.toHaveBeenCalled();
  await f.dispose();
});

it("50 scoped camera/collapse/background/rejoin cycles drain capture and page ownership", async () => {
  const f = fixture();
  f.runtime.setStageShown(false);
  for (let cycle = 0; cycle < 50; cycle++) {
    const joinId = (cycle + 1).toString(16).padStart(32, "0");
    const key = `a:voice:${joinId}`;
    f.store.setState({ cameraJoinId: joinId, voice: { ...f.voice,
      channel: { ...f.voice.channel!, joinId, video: true } } });
    const releaseStage = f.runtime.holdStage(key);
    f.runtime.requestCamera(key); await settle(f);
    expect(f.start).toHaveBeenCalledTimes(cycle + 1);
    releaseStage(); await settle(f);
    // Collapsing reception does not switch off a person's own camera.
    expect(f.stop).toHaveBeenCalledTimes(cycle);
    f.visible(false); await settle(f);
    f.visible(true); f.binding.update(); await settle(f);
    expect(f.stop).toHaveBeenCalledTimes(cycle + 1);
    expect(f.start).toHaveBeenCalledTimes(cycle + 1);
    f.store.setState({ voice: { ...f.voice, channel: null }, cameraJoinId: null });
    await settle(f);
    expect(f.runtime.active()).toBe(false);
    expect(f.runtime.getSnapshot().cameras).toHaveLength(0);
  }
  await f.dispose();
});
