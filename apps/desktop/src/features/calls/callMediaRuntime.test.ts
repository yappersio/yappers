import { expect, it, vi } from "vitest";
import { createCallMediaRuntime, startCallCameraCapture,
  type CallMediaSession } from "./callMediaRuntime";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import type { WatchController, WatchState, WatchResult } from "../screenShare/watchController";
import type { AnnouncedStream } from "../../bridge/screenShareBridge";

function fixture(locale: "en" | "tr" = "en") {
  let opening: Promise<WatchResult> | null = null;
  type Fake = WatchController & { emit(change: Partial<WatchState>): void; observers(): number };
  const controllers: Fake[] = [];
  const controller = (): Fake => {
    let attempt = 0;
    let state = { phase: "idle", sharer: null, ended: null } as WatchState;
    const listeners = new Set<() => void>();
    const pending = new Set<Promise<WatchResult>>();
    const emit = (change: Partial<WatchState>) => {
      state = { ...state, ...change };
      for (const listener of [...listeners]) listener();
    };
    const fake = { emit, observers: () => listeners.size, getState: () => state,
      subscribe(listener: () => void) { listeners.add(listener); return () => listeners.delete(listener); },
      stop: vi.fn(async () => { attempt++; emit({ phase: "idle", sharer: null, ended: null }); }),
      watch: vi.fn(async (peer) => {
        const mine = ++attempt;
        emit({ phase: "starting", sharer: peer });
        const result = opening ?? Promise.resolve({ ok: true as const });
        pending.add(result);
        try {
          const answer = await result;
          if (mine !== attempt) return { ok: false, reason: "cancelled" } as const;
          if (answer.ok) emit({ phase: "watching" });
          return answer;
        } finally { pending.delete(result); }
      }), drained: async () => { await Promise.all([...pending]); },
    } as unknown as Fake;
    controllers.push(fake);
    return fake;
  };
  const screen = controller(), notify = vi.fn();
  const text = (locale === "en" ? enCatalog : trCatalog).screenShare;
  const start = vi.fn(async (_current: () => boolean) => true), stop = vi.fn(async () => {});
  const runtime = createCallMediaRuntime({ camera: controller, screen, start, stop,
    text: () => text, notify });
  const streams = Array.from({ length: 5 }, (_, i) => ({
    sharer: { accountId: String(i), deviceId: "d" },
    info: { source: "camera", generation: "1" },
  })) as AnnouncedStream[];
  const session: CallMediaSession = { key: "account:join", ready: true, mayShare: true,
    granted: false, available: true, current: () => true, streams,
    participants: streams.map(s => s.sharer), cap: 2 };
  return { runtime, screen, controllers, start, stop, session, notify, text,
    pendingOpen(value: Promise<WatchResult>) { opening = value; } };
}

async function settle(runtime: ReturnType<typeof createCallMediaRuntime>) {
  let pending: Promise<void>;
  do { pending = runtime.settled(); await pending; } while (pending !== runtime.settled());
}

it("keeps a bounded camera page, isolates screen mode and disposes every retired controller", async () => {
  const f = fixture();
  const lease = f.runtime.enter(f.session);
  f.runtime.setVisible(true);
  await f.runtime.settled();
  const first = f.runtime.getSnapshot().cameras;
  expect(first).toHaveLength(2);
  expect(f.start).not.toHaveBeenCalled();
  f.runtime.setPage(2);
  await f.runtime.settled();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(1);
  for (const watch of first) expect(watch.controller.stop).toHaveBeenCalled();
  f.runtime.watchScreen(f.session.participants[0]!);
  await f.runtime.settled();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(0);
  expect(f.screen.watch).toHaveBeenCalledTimes(1);
  f.runtime.showCameras();
  await f.runtime.settled();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(1);
  lease.release();
  await f.runtime.settled();
  for (const controller of f.controllers) expect(controller.stop).toHaveBeenCalled();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(0);
});

it("consumes capture intent and ignores an old owner's release after account replacement", async () => {
  const f = fixture();
  f.runtime.setVisible(true);
  const old = f.runtime.enter({ ...f.session, ready: false, granted: true });
  old.update({ ...f.session, granted: true });
  await Promise.resolve();
  expect(f.start).toHaveBeenCalledTimes(1);
  f.runtime.cameraOff();
  old.update({ ...f.session, granted: true });
  expect(f.start).toHaveBeenCalledTimes(1);
  const next = f.runtime.enter({ ...f.session, key: "new-account:join" });
  f.runtime.setVisible(true);
  old.release();
  await f.runtime.settled();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(2);
  next.release();
});

it("detaches permission observers immediately and prevents late capture after cancellation", async () => {
  const listeners = new Set<() => void>();
  let current = true;
  let finish!: (on: boolean) => void;
  let guard!: () => boolean;
  const pending = new Promise<boolean>(resolve => { finish = resolve; });
  const stop = vi.fn(async () => {});
  const dispose = startCallCameraCapture(listener => {
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  }, () => current, valid => { guard = valid; return pending; }, stop);
  current = false;
  for (const listener of [...listeners]) listener();
  expect(guard()).toBe(false);
  expect(listeners.size).toBe(0);
  expect(stop).toHaveBeenCalledTimes(1);
  finish(false);
  await pending;
  dispose();
  expect(stop).toHaveBeenCalledTimes(1);
});

it("waits for cancelled camera opens before starting a screen watch", async () => {
  const f = fixture();
  let finish!: (result: { ok: true }) => void;
  const pending = new Promise<{ ok: true }>(resolve => { finish = resolve; });
  f.runtime.enter(f.session);
  f.runtime.setVisible(true);
  await f.runtime.settled();
  const cameras = f.runtime.getSnapshot().cameras;
  // The next page's controllers stand for bridge requests whose replies are pending.
  f.pendingOpen(pending);
  f.runtime.setPage(1);
  await f.runtime.settled();
  f.runtime.watchScreen(f.session.participants[0]!);
  await Promise.resolve();
  expect(f.screen.watch).not.toHaveBeenCalled();
  for (const camera of cameras) expect(camera.controller.stop).toHaveBeenCalled();
  finish({ ok: true });
  await f.runtime.settled();
  expect(f.screen.watch).toHaveBeenCalledTimes(1);
});



it("consumes hidden readiness and never captures from a hidden manual action", async () => {
  const f = fixture();
  const lease = f.runtime.enter({ ...f.session, ready: false, granted: true });
  lease.update({ ...f.session, granted: true });
  f.runtime.cameraOn();
  await settle(f.runtime);
  expect(f.start).not.toHaveBeenCalled();
  f.runtime.setVisible(true);
  lease.update({ ...f.session, granted: true });
  await settle(f.runtime);
  expect(f.start).not.toHaveBeenCalled();
  lease.release();
});

it.each([false, true])("hiding stops pending=%s capture without foreground restart", async pending => {
  const f = fixture();
  let finish!: (value: boolean) => void;
  if (pending) f.start.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
  f.runtime.setVisible(true);
  const lease = f.runtime.enter({ ...f.session, ready: false, granted: true });
  lease.update({ ...f.session, granted: true });
  await Promise.resolve();
  const guard = f.start.mock.calls[0]![0];
  if (pending) expect(guard()).toBe(true);
  else await settle(f.runtime);
  f.runtime.setStageShown(false);
  expect(f.stop).not.toHaveBeenCalled();
  f.runtime.setVisible(false);
  expect(guard()).toBe(false);
  expect(f.stop).toHaveBeenCalledTimes(1);
  f.runtime.setVisible(true);
  lease.update({ ...f.session, granted: true });
  if (pending) finish(false);
  await settle(f.runtime);
  expect(f.start).toHaveBeenCalledTimes(1);
  lease.release();
});

it.each([false, true])("revokes the exact screen device while queued=%s", async queued => {
  const f = fixture();
  let finish!: (result: WatchResult) => void;
  if (queued) f.pendingOpen(new Promise(resolve => { finish = resolve; }));
  const lease = f.runtime.enter(f.session);
  f.runtime.setVisible(true);
  await f.runtime.settled();
  const peer = f.session.participants[0]!;
  f.runtime.watchScreen(peer);
  if (!queued) await settle(f.runtime);
  lease.update({ ...f.session, participants: [
    { ...peer, deviceId: "other-device" }, ...f.session.participants.slice(1),
  ] });
  if (queued) finish({ ok: true });
  await settle(f.runtime);
  expect(f.runtime.getSnapshot().mode).toBe("cameras");
  if (queued) expect(f.screen.watch).not.toHaveBeenCalled();
  else expect(f.screen.stop).toHaveBeenCalled();
  expect(f.runtime.getSnapshot().cameras.every(c => c.peer.accountId !== peer.accountId)).toBe(true);
  lease.release();
});

it("keeps healthy watches and lowers capacity after decoder overload", async () => {
  const f = fixture();
  const lease = f.runtime.enter({ ...f.session, cap: 4 });
  f.runtime.setVisible(true);
  await settle(f.runtime);
  const [bad, healthy] = f.controllers.slice(1);
  const stopped = vi.mocked(healthy!.stop).mock.calls.length;
  bad!.emit({ overloaded: true });
  await settle(f.runtime);
  expect(bad!.stop).toHaveBeenCalled();
  expect(vi.mocked(healthy!.stop).mock.calls).toHaveLength(stopped);
  expect(f.runtime.getSnapshot().cameras[0]!.reason).toBe("decode_failed");
  lease.update({ ...f.session, cap: 2 });
  await settle(f.runtime);
  healthy!.emit({ overloaded: true });
  await settle(f.runtime);
  f.runtime.setPage(1);
  await settle(f.runtime);
  const next = f.runtime.getSnapshot().cameras;
  expect(next.filter(c => c.controller.getState().phase === "watching")).toHaveLength(1);
  lease.release();
  await settle(f.runtime);
  expect(f.controllers.every(c => c.observers() === 0)).toBe(true);
});

it.each(["en", "tr"] as const)("reports terminal camera failures once in %s without retries", async locale => {
  for (const reason of ["full", "unavailable", "decode_failed"] as const) {
    const f = fixture(locale);
    const lease = f.runtime.enter(f.session);
    f.runtime.setVisible(true);
    await settle(f.runtime);
    const camera = f.controllers[1]!;
    camera.emit({ phase: "idle", ended: { reason, sharer: f.session.participants[0]!, seq: 1 } });
    camera.emit({ ended: { reason, sharer: f.session.participants[0]!, seq: 2 } });
    lease.update({ ...f.session });
    await settle(f.runtime);
    expect(f.notify).toHaveBeenCalledTimes(1);
    expect(f.notify.mock.calls[0]![0].title).toBe(f.text.watchEnded(reason));
    expect(f.runtime.getSnapshot().cameras[0]!.reason).toBe(reason);
    expect(camera.watch).toHaveBeenCalledTimes(1);
    lease.release();
    await settle(f.runtime);
    expect(camera.observers()).toBe(0);
  }
});

it("reports a decoder allocation rejection and suppresses expected Off/leave", async () => {
  const f = fixture();
  f.pendingOpen(Promise.resolve({ ok: false, reason: "backend", code: "screen_share_decode_failed" }));
  const lease = f.runtime.enter({ ...f.session, cap: 1 });
  f.runtime.setVisible(true);
  await settle(f.runtime);
  expect(f.notify).toHaveBeenCalledTimes(1);
  expect(f.runtime.getSnapshot().cameras[0]!.reason).toBe("decode_failed");
  lease.release();
  await settle(f.runtime);
  expect(f.notify).toHaveBeenCalledTimes(1);
  const off = fixture();
  const offLease = off.runtime.enter(off.session);
  off.runtime.setVisible(true);
  await settle(off.runtime);
  off.controllers[1]!.emit({ ended: { reason: "stream_ended", seq: 1,
    sharer: off.session.participants[0]! } });
  expect(off.notify).not.toHaveBeenCalled();
  offLease.release();
  await settle(off.runtime);
});

it("reports a rejected open as unavailable once and releases its observer", async () => {
  const f = fixture();
  f.pendingOpen(Promise.reject(new Error("bridge rejected")));
  const lease = f.runtime.enter({ ...f.session, cap: 1 });
  f.runtime.setVisible(true);
  await settle(f.runtime);
  expect(f.notify).toHaveBeenCalledTimes(1);
  expect(f.notify.mock.calls[0]![0].title).toBe(f.text.watchEnded("unavailable"));
  expect(f.runtime.getSnapshot().cameras[0]!.reason).toBe("unavailable");
  lease.update({ ...f.session, cap: 1 });
  await settle(f.runtime);
  expect(f.controllers[1]!.watch).toHaveBeenCalledTimes(1);
  lease.release();
  await settle(f.runtime);
  expect(f.controllers[1]!.observers()).toBe(0);
});

it("accepts a fresh explicit grant after an unrelated hidden ringing interval", async () => {
  const f = fixture();
  const lease = f.runtime.enter({ ...f.session, ready: false });
  f.runtime.setVisible(false);
  f.runtime.setVisible(true);
  lease.update({ ...f.session, ready: false, granted: true });
  lease.update({ ...f.session, granted: true });
  await settle(f.runtime);
  expect(f.start).toHaveBeenCalledTimes(1);
  lease.release();
  await settle(f.runtime);
});
