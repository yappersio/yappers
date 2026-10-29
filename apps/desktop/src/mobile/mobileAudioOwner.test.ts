import { expect, it, vi } from "vitest";
import type { MobileAudioState } from "../bridge/mobileAudioBridge";
import { createMobileAudioOwner, mobileCallAudio } from "./mobileAudioOwner";

function fixture() {
  const native: MobileAudioState = { supported: true, active: true, sessionKey: 1,
    route: "earpiece", speaker: false, aecAvailable: true, aecEnabled: true,
    bluetoothPermissionNeeded: false, muted: true, idleMuted: false, serviceActive: true,
    notificationVisible: true, captureActive: true, speechActivity: 0, error: null };
  let visible = true;
  const subscriptions = new Set<() => void>(), timers = new Set<() => void>();
  const add = (set: Set<() => void>, tick: () => void) => { set.add(tick); return () => { set.delete(tick); }; };
  const read = vi.fn(async () => ({ ...native }));
  const speaker = vi.fn(async (on: boolean, session: number): Promise<MobileAudioState> => ({ ...native, speaker: on, sessionKey: session }));
  const owner = createMobileAudioOwner(true, { read, speaker, visible: () => visible,
    onVisibility: changed => add(subscriptions, changed), every: tick => add(timers, tick),
    later: tick => add(timers, tick) });
  return { native, read, speaker, owner, subscriptions, timers,
    visibility(on: boolean) { visible = on; for (const tick of subscriptions) tick(); } };
}
const settle = async () => { await Promise.resolve(); await Promise.resolve(); };

it("uses actual mute readback, waits for synchronization and reports read/output/capture failures", async () => {
  const f = fixture(), stop = f.owner.start(); await settle();
  expect(mobileCallAudio(f.owner.getSnapshot(), true, false)).toMatchObject({
    muted: true, flagsDisabled: true, notice: null });
  f.native.muted = false; await f.owner.refresh();
  expect(mobileCallAudio(f.owner.getSnapshot(), true, false).flagsDisabled).toBe(false);
  f.read.mockRejectedValueOnce(new Error("native read failed")); await f.owner.refresh();
  expect(mobileCallAudio(f.owner.getSnapshot(), true, false)).toMatchObject({
    flagsDisabled: true, notice: "capture" });
  await f.owner.refresh();
  f.speaker.mockResolvedValueOnce({ ...f.native, speaker: false }); await f.owner.toggle();
  expect(f.owner.getSnapshot().failure).toBe("route");
  f.speaker.mockRejectedValueOnce(new Error("route failed")); await f.owner.toggle();
  expect(f.owner.getSnapshot().state?.speaker).toBe(false);
  expect(mobileCallAudio(f.owner.getSnapshot(), true, false).notice).toBe("route");
  await f.owner.toggle();
  expect(f.speaker).toHaveBeenLastCalledWith(true, 1);
  expect(f.owner.getSnapshot().failure).toBeNull();
  f.native.idleMuted = true; await f.owner.refresh();
  expect(mobileCallAudio(f.owner.getSnapshot(), true, false).notice).toBe("idle");
  f.native.idleMuted = false; f.native.captureActive = false; await f.owner.refresh();
  expect(mobileCallAudio(f.owner.getSnapshot(), true, false).notice).toBe("capture");
  stop(); expect(f.subscriptions.size).toBe(0); expect(f.timers.size).toBe(0);
});

it("drops pending readbacks across background, disposal and a restarted owner", async () => {
  const f = fixture(); let finish!: (state: MobileAudioState) => void;
  f.read.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  const stop = f.owner.start();
  f.visibility(false); finish({ ...f.native, muted: false }); await settle();
  expect(f.owner.getSnapshot().state).toBeNull();
  f.native.muted = false; f.visibility(true); await settle();
  f.native.speechActivity = 2; await f.owner.refresh();
  expect(f.owner.getSnapshot().localSpeaking).toBe(true);
  f.visibility(false);
  expect(f.owner.getSnapshot().localSpeaking).toBe(false);
  stop();
  const next = f.owner.start(); f.visibility(true); await settle();
  expect(f.owner.getSnapshot().failure).toBeNull();
  next(); expect(f.subscriptions.size).toBe(0); expect(f.timers.size).toBe(0);
});

it("does not publish a late route result into the next native session", async () => {
  const f = fixture(), stop = f.owner.start(); await settle();
  let complete!: (state: MobileAudioState) => void;
  f.speaker.mockImplementationOnce(() => new Promise(resolve => { complete = resolve; }));
  const switching = f.owner.toggle();
  expect(f.owner.getSnapshot().busy).toBe(true);
  expect(mobileCallAudio(f.owner.getSnapshot(), true, true).flagsDisabled).toBe(true);
  stop(); f.native.sessionKey = 2;
  const next = f.owner.start(); await settle();
  complete({ ...f.native, sessionKey: 1, speaker: true }); await switching;
  expect(f.owner.getSnapshot().state?.sessionKey).toBe(2);
  expect(f.owner.getSnapshot().state?.speaker).toBe(false);
  expect(f.owner.getSnapshot().busy).toBe(false);
  next(); expect(f.subscriptions.size).toBe(0); expect(f.timers.size).toBe(0);
});

it("checks fresh capture readback on retry and publishes repeated failed operations", async () => {
  const f = fixture(), stop = f.owner.start(); await settle();
  f.native.muted = false; f.native.captureActive = false; f.native.error = "capture_failed";
  await f.owner.refresh();
  const retry = vi.fn(async () => {});
  await f.owner.recover(retry); await f.owner.recover(retry);
  expect(f.owner.getSnapshot().result).toBe(2);
  expect(mobileCallAudio(f.owner.getSnapshot(), true, false).notice).toBe("capture");
  await f.owner.recover(async () => { f.native.captureActive = true; f.native.error = null; });
  expect(mobileCallAudio(f.owner.getSnapshot(), true, false).notice).toBeNull();
  expect(f.owner.getSnapshot().busy).toBe(false);
  stop();
});
