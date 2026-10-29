import { startCallCameraCapture } from "./callCameraCapture";
import { expect, it, vi } from "vitest";
import { createCallMediaRuntime } from "./callMediaRuntime";
import type { CallMediaSession } from "./callMediaModel";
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
      subscribe(listener: () => void) {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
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
  const session: CallMediaSession = { key: "account:join", requestKey: "account:request", ready: true, cancelled: false, mayShare: true,
    requested: true, granted: false, available: true, current: () => true, streams,
    participants: streams.map(s => s.sharer), cap: 2 };
  return { runtime, screen, controllers, start, stop, session, notify, text,
    pendingOpen(value: Promise<WatchResult>) { opening = value; } };
}

async function settle(runtime: ReturnType<typeof createCallMediaRuntime>) {
  let pending: Promise<void>;
  do { pending = runtime.settled(); await pending; } while (pending !== runtime.settled());
}

async function enter(f: ReturnType<typeof fixture>, session = f.session) {
  const lease = f.runtime.enter(session);
  f.runtime.setVisible(true);
  await settle(f.runtime);
  return lease;
}

it("keeps a bounded camera page, isolates screen mode and disposes every retired controller", async () => {
  const f = fixture();
  const lease = await enter(f);
  const first = f.runtime.getSnapshot().cameras;
  expect(first).toHaveLength(2);
  expect(f.start).not.toHaveBeenCalled();
  f.runtime.setPage(2);
  await f.runtime.settled();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(1);
  for (const watch of first) expect(watch.controller.stop).toHaveBeenCalled();
  lease.update({ ...f.session, streams: f.session.streams.map((s, i) =>
    i === 0 ? { ...s, info: { ...s.info, source: "screen" } } : s) });
  f.runtime.watchScreen(f.session.participants[0]!);
  await f.runtime.settled();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(0);
  expect(f.screen.watch).toHaveBeenCalledTimes(1);
  f.runtime.setStageShown(false); await settle(f.runtime);
  expect(f.runtime.getSnapshot().mode).toBe("screen");
  expect(f.screen.getState().phase).toBe("idle");
  f.runtime.setStageShown(true); await settle(f.runtime);
  expect(f.screen.watch).toHaveBeenCalledTimes(2);
  f.runtime.showCameras();
  await f.runtime.settled();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(2);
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
  const next = f.runtime.enter({ ...f.session, key: "new-account:join", requestKey: "new-account:request" });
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

it.each(["keep", "queued", "live"] as const)("drains opens before screen mode: %s", async revocation => {
  const f = fixture();
  let finish!: (result: { ok: true }) => void;
  const lease = await enter(f);
  const cameras = f.runtime.getSnapshot().cameras;
  // The next page's controllers stand for bridge requests whose replies are pending.
  f.pendingOpen(new Promise(resolve => { finish = resolve; }));
  f.runtime.setPage(1);
  await f.runtime.settled();
  const peer = f.session.participants[0]!;
  const session = { ...f.session, streams: f.session.streams.map((s, i) =>
    i === 0 ? { ...s, info: { ...s.info, source: "screen" as const } } : s) };
  lease.update(session);
  f.runtime.watchScreen(peer);
  await Promise.resolve();
  expect(f.screen.watch).not.toHaveBeenCalled();
  const revoke = () => lease.update({ ...session, participants: [
    { ...peer, deviceId: "other-device" }, ...f.session.participants.slice(1),
  ] });
  if (revocation === "queued") revoke();
  for (const camera of cameras) expect(camera.controller.stop).toHaveBeenCalled();
  finish({ ok: true });
  await settle(f.runtime);
  if (revocation === "live") {
    revoke();
    await settle(f.runtime);
    expect(f.screen.stop).toHaveBeenCalled();
  }
  expect(f.screen.watch).toHaveBeenCalledTimes(revocation === "queued" ? 0 : 1);
  expect(f.runtime.getSnapshot().mode).toBe(revocation === "keep" ? "screen" : "cameras");
  if (revocation !== "keep") {
    expect(f.runtime.getSnapshot().cameras.every(c => c.peer.accountId !== peer.accountId)).toBe(true);
  }
  lease.release();
  await settle(f.runtime);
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
  f.runtime.setVisible(true);
  expect(f.notify).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
    title: f.text.cameraBackground,
  }));
  lease.update({ ...f.session, granted: true });
  if (pending) finish(false);
  await settle(f.runtime);
  expect(f.start).toHaveBeenCalledTimes(1);
  lease.release();
});

it("keeps healthy watches and lowers capacity after decoder overload", async () => {
  const f = fixture();
  const lease = await enter(f, { ...f.session, cap: 4 });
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

it.each(["en", "tr"] as const)("reports terminal failures once in %s without retries", async locale => {
  for (const [reason, result] of [
    ["unavailable", null], ["decode_failed", null],
    ["decode_failed", { ok: false, reason: "backend", code: "screen_share_decode_failed" }],
    ["unavailable", new Error("bridge rejected")],
  ] as const) {
    const f = fixture(locale);
    if (result) {
      f.pendingOpen(result instanceof Error ? Promise.reject(result) : Promise.resolve(result));
    }
    const session: CallMediaSession = { ...f.session, cap: 1 };
    const lease = await enter(f, session);
    const camera = f.controllers[1]!;
    if (result === null) {
      for (const seq of [1, 2]) camera.emit({ phase: "idle",
        ended: { reason, sharer: session.participants[0]!, seq } });
    }
    lease.update({ ...session });
    await settle(f.runtime);
    expect(f.notify).toHaveBeenCalledTimes(1);
    expect(f.notify.mock.calls[0]![0].title).toBe(f.text.watchEnded(reason));
    expect(f.runtime.getSnapshot().cameras[0]!.reason).toBe(reason);
    expect(camera.watch).toHaveBeenCalledTimes(1);
    lease.release();
    await settle(f.runtime);
    expect(f.notify).toHaveBeenCalledTimes(1);
    expect(camera.observers()).toBe(0);
  }
});

it("asks a full sharer again while wanted, tells once and admits when a place frees", async () => {
  vi.useFakeTimers();
  try {
    const f = fixture(), session: CallMediaSession = { ...f.session, cap: 1 };
    // Refused viewers stay starting: the sharer answers the open with Full, not with a picture.
    f.pendingOpen(Promise.resolve({ ok: false, reason: "cancelled" }));
    const lease = await enter(f, session);
    const camera = f.controllers[1]!;
    const refuse = (seq: number) => camera.emit({ phase: "idle",
      ended: { reason: "full", sharer: session.participants[0]!, seq } });
    for (const [seq, wait] of [[1, 15_000], [2, 30_000], [3, 60_000], [4, 60_000]] as const) {
      if (seq === 4) f.pendingOpen(Promise.resolve({ ok: true }));
      refuse(seq);
      await settle(f.runtime);
      expect(f.runtime.getSnapshot().cameras[0]!.reason).toBe("full");
      await vi.advanceTimersByTimeAsync(wait - 1);
      expect(camera.watch).toHaveBeenCalledTimes(seq);
      await vi.advanceTimersByTimeAsync(1);
      expect(camera.watch).toHaveBeenCalledTimes(seq + 1);
    }
    expect(camera.getState().phase).toBe("watching");
    expect(f.runtime.getSnapshot().cameras[0]!.reason).toBeNull();
    expect(f.notify).toHaveBeenCalledTimes(1);
    refuse(5);
    await settle(f.runtime);
    expect(f.notify).toHaveBeenCalledTimes(2);
    lease.release();
    await settle(f.runtime);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(camera.watch).toHaveBeenCalledTimes(5);
  } finally { vi.useRealTimers(); }
});

it("suppresses expected camera Off/leave", async () => {
  const f = fixture();
  const lease = await enter(f);
  f.controllers[1]!.emit({ ended: { reason: "stream_ended", seq: 1,
    sharer: f.session.participants[0]! } });
  lease.release();
  await settle(f.runtime);
  expect(f.notify).not.toHaveBeenCalled();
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

it.each(["en", "tr"] as const)("reports a refused screen watch once in %s and restores cameras", async locale => {
  const f = fixture(locale);
  const lease = await enter(f);
  lease.update({ ...f.session, streams: f.session.streams.map((s, i) =>
    i === 0 ? { ...s, info: { ...s.info, source: "screen" } } : s) });
  vi.mocked(f.screen.watch).mockResolvedValueOnce({
    ok: false, reason: "backend", code: "screen_share_sharer_unreachable",
  });
  expect(await f.runtime.watchScreen(f.session.participants[0]!)).toBe(false);
  expect(f.notify).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
    title: f.text.watchFailure("screen_share_sharer_unreachable"),
  }));
  expect(f.runtime.getSnapshot().mode).toBe("cameras");
  expect(f.runtime.getSnapshot().cameras).toHaveLength(2);
  lease.release(); await settle(f.runtime);
});

it("stage holds survive owner attachment and an old stage cannot hide its replacement", async () => {
  const f = fixture();
  f.runtime.setStageShown(false);
  const oldStage = f.runtime.holdStage(f.session.requestKey);
  const lease = await enter(f);
  expect(f.runtime.getSnapshot().cameras).toHaveLength(2);
  const next = { ...f.session, key: "next", requestKey: "next" };
  const nextStage = f.runtime.holdStage(next.requestKey);
  f.runtime.enter(next); oldStage(); lease.release(); await settle(f.runtime);
  expect(f.runtime.getSnapshot().cameras).toHaveLength(2);
  nextStage(); await settle(f.runtime);
  expect(f.runtime.getSnapshot().cameras).toHaveLength(0);
});

it("prepares only the selected pending camera page, then opens once after its real info", async () => {
  const f = fixture(), prepareReception = vi.fn(async () => {});
  const session = { ...f.session, streams: [], cameraHints: f.session.participants, prepareReception };
  const lease = await enter(f, session);
  expect(prepareReception).toHaveBeenLastCalledWith(session.participants.slice(0, 2));
  expect(f.runtime.getSnapshot().cameras).toHaveLength(2);
  expect(f.controllers).toHaveLength(3);
  expect(f.controllers.slice(1).every(c => vi.mocked(c.watch).mock.calls.length === 0)).toBe(true);
  lease.update({ ...session, streams: f.session.streams }); await settle(f.runtime);
  expect(f.controllers).toHaveLength(3);
  expect(f.controllers.slice(1).every(c => vi.mocked(c.watch).mock.calls.length === 1)).toBe(true);
  f.runtime.setPage(1); await settle(f.runtime);
  expect(prepareReception).toHaveBeenLastCalledWith(session.participants.slice(2, 4));
  lease.release(); await settle(f.runtime);
  expect(prepareReception).toHaveBeenLastCalledWith([]);
});

it.each(["full", "stream_ended", "dismissed"] as const)(
  "returns from an asynchronously %s screen without retrying it on updates", async end => {
    const f = fixture(), peer = f.session.participants[0]!;
    const session = { ...f.session, streams: f.session.streams.map((stream, i) =>
      i === 0 ? { ...stream, info: { ...stream.info, source: "screen" as const } } : stream) };
    const lease = await enter(f, session);
    expect(await f.runtime.watchScreen(peer)).toBe(true);
    f.screen.emit({ phase: "idle", sharer: null,
      ended: end === "dismissed" ? null : { reason: end, sharer: peer, seq: 1 } });
    await settle(f.runtime);
    expect(f.runtime.getSnapshot().mode).toBe("cameras");
    expect(f.runtime.getSnapshot().cameras).toHaveLength(2);
    lease.update({ ...session }); await settle(f.runtime);
    expect(f.screen.watch).toHaveBeenCalledTimes(1);
    expect(f.notify).toHaveBeenCalledTimes(end === "dismissed" ? 0 : 1);
    lease.release(); await settle(f.runtime);
    expect(f.screen.observers()).toBe(0);
  },
);
