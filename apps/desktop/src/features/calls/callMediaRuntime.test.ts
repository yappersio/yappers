import { startCallCameraCapture } from "./callCameraCapture";
import { expect, it, vi } from "vitest";
import { createCallMediaRuntime } from "./callMediaRuntime";
import type { CallMediaSession } from "./callMediaModel";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import type { WatchController, WatchState, WatchResult } from "../screenShare/watchController";
import type { AnnouncedStream, StreamPeer } from "../../bridge/screenShareBridge";
import { settle } from "../../test/settle";

function fixture(locale: "en" | "tr" = "en", shared?: () => boolean) {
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
        emit({ phase: "starting", sharer: peer, ended: null });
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
    cameraShared: shared ?? (() => start.mock.calls.length > stop.mock.calls.length),
    text: () => text, notify });
  // The call stage shows, as `useCallMediaStage` holds it.
  let releaseStage = runtime.holdStage("account:request");
  const streams = Array.from({ length: 5 }, (_, i) => ({
    sharer: { accountId: String(i), deviceId: "d" },
    info: { source: "camera", generation: "1" },
  })) as AnnouncedStream[];
  const session: CallMediaSession = { key: "account:join", requestKey: "account:request",
    ready: true, cancelled: false, mayShare: true,
    requested: true, granted: false, available: true, current: () => true, streams,
    participants: streams.map(s => s.sharer), cap: 2 };
  return { runtime, screen, controllers, start, stop, session, notify, text,
    hideStage() { releaseStage(); },
    showStage() { releaseStage = runtime.holdStage(session.requestKey); },
    pendingOpen(value: Promise<WatchResult>) { opening = value; } };
}

async function enter(f: ReturnType<typeof fixture>, session = f.session) {
  const lease = f.runtime.enter(session);
  f.runtime.setVisible(true);
  await settle();
  return lease;
}

it("keeps a bounded camera page, isolates screen mode, disposes retired controllers", async () => {
  const f = fixture();
  const lease = await enter(f);
  const first = f.runtime.getSnapshot().cameras;
  expect(first).toHaveLength(2);
  expect(f.start).not.toHaveBeenCalled();
  f.runtime.setPage(2);
  await settle();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(1);
  for (const watch of first) expect(watch.controller.stop).toHaveBeenCalled();
  lease.update({ ...f.session, streams: f.session.streams.map((s, i) =>
    i === 0 ? { ...s, info: { ...s.info, source: "screen" } } : s) });
  f.runtime.watchScreen(f.session.participants[0]!);
  await settle();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(0);
  expect(f.screen.watch).toHaveBeenCalledTimes(1);
  f.hideStage(); await settle();
  expect(f.runtime.getSnapshot().mode).toBe("screen");
  expect(f.screen.getState().phase).toBe("idle");
  f.showStage(); await settle();
  expect(f.screen.watch).toHaveBeenCalledTimes(2);
  f.runtime.showCameras();
  await settle();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(2);
  lease.release();
  await settle();
  for (const controller of f.controllers) expect(controller.stop).toHaveBeenCalled();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(0);
});

it("consumes capture intent and ignores an old owner's release after replacement", async () => {
  const f = fixture();
  f.runtime.setVisible(true);
  const old = f.runtime.enter({ ...f.session, ready: false, granted: true });
  old.update({ ...f.session, granted: true });
  await Promise.resolve();
  expect(f.start).toHaveBeenCalledTimes(1);
  f.runtime.cameraOff();
  old.update({ ...f.session, granted: true });
  expect(f.start).toHaveBeenCalledTimes(1);
  f.runtime.holdStage("new-account:request");
  const next = f.runtime.enter({ ...f.session, key: "new-account:join",
    requestKey: "new-account:request" });
  f.runtime.setVisible(true);
  old.release();
  await settle();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(2);
  next.release();
});

it("detaches permission observers at once and prevents late capture after cancel", async () => {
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

const REVOCATIONS = ["keep", "queued", "live"] as const;
it.each(REVOCATIONS)("drains opens before screen mode: %s", async revocation => {
  const f = fixture();
  let finish!: (result: { ok: true }) => void;
  const lease = await enter(f);
  const cameras = f.runtime.getSnapshot().cameras;
  // The next page's controllers stand for bridge requests whose replies are pending.
  f.pendingOpen(new Promise(resolve => { finish = resolve; }));
  f.runtime.setPage(1);
  await settle();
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
  await settle();
  if (revocation === "live") {
    revoke();
    await settle();
    expect(f.screen.stop).toHaveBeenCalled();
  }
  expect(f.screen.watch).toHaveBeenCalledTimes(revocation === "queued" ? 0 : 1);
  expect(f.runtime.getSnapshot().mode).toBe(revocation === "keep" ? "screen" : "cameras");
  if (revocation !== "keep") {
    const cameras = f.runtime.getSnapshot().cameras;
    expect(cameras.every(c => c.peer.accountId !== peer.accountId)).toBe(true);
  }
  lease.release();
  await settle();
});

it("consumes hidden readiness and never captures from a hidden manual action", async () => {
  const f = fixture();
  const lease = f.runtime.enter({ ...f.session, ready: false, granted: true });
  lease.update({ ...f.session, granted: true });
  f.runtime.cameraOn();
  await settle();
  expect(f.start).not.toHaveBeenCalled();
  f.runtime.setVisible(true);
  lease.update({ ...f.session, granted: true });
  await settle();
  expect(f.start).not.toHaveBeenCalled();
  lease.release();
});

it.each([false, true])("hiding stops pending=%s capture, no foreground restart", async pending => {
  const f = fixture();
  let finish!: (value: boolean) => void;
  if (pending) f.start.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
  f.runtime.setVisible(true);
  const lease = f.runtime.enter({ ...f.session, ready: false, granted: true });
  lease.update({ ...f.session, granted: true });
  await Promise.resolve();
  const guard = f.start.mock.calls[0]![0];
  if (pending) expect(guard()).toBe(true);
  else await settle();
  f.hideStage();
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
  await settle();
  expect(f.start).toHaveBeenCalledTimes(1);
  lease.release();
});

it("keeps healthy watches and lowers capacity after decoder overload", async () => {
  const f = fixture();
  const lease = await enter(f, { ...f.session, cap: 4 });
  const [bad, healthy] = f.controllers.slice(1);
  const stopped = vi.mocked(healthy!.stop).mock.calls.length;
  bad!.emit({ overloaded: true });
  await settle();
  expect(bad!.stop).toHaveBeenCalled();
  expect(vi.mocked(healthy!.stop).mock.calls).toHaveLength(stopped);
  expect(f.runtime.getSnapshot().cameras[0]!.reason).toBe("decode_failed");
  lease.update({ ...f.session, cap: 2 });
  await settle();
  healthy!.emit({ overloaded: true });
  await settle();
  f.runtime.setPage(1);
  await settle();
  const next = f.runtime.getSnapshot().cameras;
  expect(next.filter(c => c.controller.getState().phase === "watching")).toHaveLength(1);
  lease.release();
  await settle();
  expect(f.controllers.every(c => c.observers() === 0)).toBe(true);
});

const LOCALES = ["en", "tr"] as const;
it.each(LOCALES)("reports terminal failures once in %s without retries", async locale => {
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
    await settle();
    expect(f.notify).toHaveBeenCalledTimes(1);
    expect(f.notify.mock.calls[0]![0].title).toBe(f.text.watchEnded(reason));
    expect(f.runtime.getSnapshot().cameras[0]!.reason).toBe(reason);
    expect(camera.watch).toHaveBeenCalledTimes(1);
    lease.release();
    await settle();
    expect(f.notify).toHaveBeenCalledTimes(1);
    expect(camera.observers()).toBe(0);
  }
});

it("asks a full sharer again while wanted, tells once and admits when a place frees", async () => {
  vi.useFakeTimers();
  try {
    const f = fixture(), session: CallMediaSession = { ...f.session, cap: 1 };
    // Each open reaches "watching" before the sharer's Full refusal, as the bridge's does.
    const lease = await enter(f, session);
    const camera = f.controllers[1]!;
    const refuse = (seq: number) => camera.emit({ phase: "idle",
      ended: { reason: "full", sharer: session.participants[0]!, seq } });
    for (const [seq, wait] of [[1, 15_000], [2, 30_000], [3, 60_000], [4, 60_000]] as const) {
      expect(camera.getState().phase).toBe("watching");
      refuse(seq);
      await settle();
      expect(f.runtime.getSnapshot().cameras[0]!.reason).toBe("full");
      await vi.advanceTimersByTimeAsync(wait - 1);
      expect(camera.watch).toHaveBeenCalledTimes(seq);
      await vi.advanceTimersByTimeAsync(1);
      expect(camera.watch).toHaveBeenCalledTimes(seq + 1);
    }
    camera.emit({ playing: true });
    expect(f.runtime.getSnapshot().cameras[0]!.reason).toBeNull();
    expect(f.notify).toHaveBeenCalledTimes(1);
    refuse(5);
    await settle();
    expect(f.notify).toHaveBeenCalledTimes(2);
    lease.release();
    await settle();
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
  await settle();
  expect(f.notify).not.toHaveBeenCalled();
});

it("accepts a fresh explicit grant after an unrelated hidden ringing interval", async () => {
  const f = fixture();
  const lease = f.runtime.enter({ ...f.session, ready: false });
  f.runtime.setVisible(false);
  f.runtime.setVisible(true);
  lease.update({ ...f.session, ready: false, granted: true });
  lease.update({ ...f.session, granted: true });
  await settle();
  expect(f.start).toHaveBeenCalledTimes(1);
  lease.release();
  await settle();
});

it.each(LOCALES)("reports a refused screen watch once in %s, restoring cameras", async locale => {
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
  lease.release(); await settle();
});

it("stage holds survive owner attachment; an old stage cannot hide its successor", async () => {
  const f = fixture();
  f.hideStage();
  const oldStage = f.runtime.holdStage(f.session.requestKey);
  const lease = await enter(f);
  expect(f.runtime.getSnapshot().cameras).toHaveLength(2);
  const next = { ...f.session, key: "next", requestKey: "next" };
  const nextStage = f.runtime.holdStage(next.requestKey);
  f.runtime.enter(next); oldStage(); lease.release(); await settle();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(2);
  nextStage(); await settle();
  expect(f.runtime.getSnapshot().cameras).toHaveLength(0);
});

it("prepares only the selected pending page, then opens once after its real info", async () => {
  const f = fixture(), prepareReception = vi.fn(async () => {});
  const session = { ...f.session, streams: [], cameraHints: f.session.participants,
    prepareReception };
  const lease = await enter(f, session);
  expect(prepareReception).toHaveBeenLastCalledWith(session.participants.slice(0, 2));
  expect(f.runtime.getSnapshot().cameras).toHaveLength(2);
  expect(f.controllers).toHaveLength(3);
  expect(f.controllers.slice(1).every(c => vi.mocked(c.watch).mock.calls.length === 0)).toBe(true);
  lease.update({ ...session, streams: f.session.streams }); await settle();
  expect(f.controllers).toHaveLength(3);
  expect(f.controllers.slice(1).every(c => vi.mocked(c.watch).mock.calls.length === 1)).toBe(true);
  f.runtime.setPage(1); await settle();
  expect(prepareReception).toHaveBeenLastCalledWith(session.participants.slice(2, 4));
  lease.release(); await settle();
  expect(prepareReception).toHaveBeenLastCalledWith([]);
});

it.each(["full", "dismissed", "stream_ended"] as const)(
  "returns from an asynchronously %s screen without retrying it on updates", async end => {
    const f = fixture(), peer = f.session.participants[0]!;
    const session = { ...f.session, streams: f.session.streams.map((stream, i) =>
      i === 0 ? { ...stream, info: { ...stream.info, source: "screen" as const } } : stream) };
    const lease = await enter(f, session);
    expect(await f.runtime.watchScreen(peer)).toBe(true);
    f.screen.emit({ phase: "idle", sharer: null,
      ended: end === "dismissed" ? null : { reason: end, sharer: peer, seq: 1 } });
    await settle();
    expect(f.runtime.getSnapshot().mode).toBe("cameras");
    expect(f.runtime.getSnapshot().cameras).toHaveLength(2);
    lease.update({ ...session }); await settle();
    expect(f.screen.watch).toHaveBeenCalledTimes(1);
    expect(f.notify).toHaveBeenCalledTimes(end === "dismissed" ? 0 : 1);
    lease.release(); await settle();
    expect(f.screen.observers()).toBe(0);
  },
);

it.each([[30_000, 2], [61_000, 1]] as const)(
  "watches a screen restarted %s ms after it ended again on its own while within a minute",
  async (after, watches) => {
    vi.useFakeTimers();
    vi.spyOn(Math, "random").mockReturnValue(0.5);
    try {
      const f = fixture(), peer = f.session.participants[0]!;
      const screenOf = (generation: string) => ({ ...f.session, streams: f.session.streams.map(
        (stream, i) => i === 0 ? { ...stream, info: { source: "screen" as const, generation } }
          : stream) }) as CallMediaSession;
      const lease = await enter(f, screenOf("1"));
      expect(await f.runtime.watchScreen(peer)).toBe(true);
      f.screen.emit({ phase: "idle", sharer: null,
        ended: { reason: "stream_ended", sharer: peer, seq: 1 } });
      await settle();
      expect(f.runtime.getSnapshot().mode).toBe("cameras");
      lease.update(screenOf("1"));
      await vi.advanceTimersByTimeAsync(after);
      lease.update(screenOf("2"));
      // Each viewer waits its own random moment before it asks the sharer again.
      await vi.advanceTimersByTimeAsync(749);
      expect(f.screen.watch).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(1);
      expect(f.screen.watch).toHaveBeenCalledTimes(watches);
      expect(f.runtime.getSnapshot().mode).toBe(watches === 2 ? "screen" : "cameras");
      lease.release(); await settle();
    } finally { vi.useRealTimers(); vi.restoreAllMocks(); }
  },
);

it("re-watches a stream first seen at the end of the minute when its wait runs late", async () => {
  vi.useFakeTimers();
  vi.spyOn(Math, "random").mockReturnValue(0.99);
  try {
    const f = fixture(), peer = f.session.participants[0]!;
    const screenOf = (generation: string) => ({ ...f.session, streams: f.session.streams.map(
      (stream, i) => i === 0 ? { ...stream, info: { source: "screen" as const, generation } }
        : stream) }) as CallMediaSession;
    const lease = await enter(f, screenOf("1"));
    expect(await f.runtime.watchScreen(peer)).toBe(true);
    f.screen.emit({ phase: "idle", sharer: null,
      ended: { reason: "stream_ended", sharer: peer, seq: 1 } });
    await vi.advanceTimersByTimeAsync(59_500);
    // Its wait (1485 ms) ends past the minute, and the timer runs 5 ms late.
    lease.update(screenOf("2"));
    vi.setSystemTime(Date.now() + 5);
    await vi.advanceTimersByTimeAsync(1_485);
    expect(f.screen.watch).toHaveBeenCalledTimes(2);
    expect(f.runtime.getSnapshot().mode).toBe("screen");
    lease.release(); await settle();
  } finally { vi.useRealTimers(); vi.restoreAllMocks(); }
});

it("re-watches when the restart's own timer runs a moment early", async () => {
  vi.useFakeTimers();
  vi.spyOn(Math, "random").mockReturnValue(0.5);
  try {
    const f = fixture(), peer = f.session.participants[0]!;
    const screenOf = (generation: string) => ({ ...f.session, streams: f.session.streams.map(
      (stream, i) => i === 0 ? { ...stream, info: { source: "screen" as const, generation } }
        : stream) }) as CallMediaSession;
    const lease = await enter(f, screenOf("1"));
    expect(await f.runtime.watchScreen(peer)).toBe(true);
    f.screen.emit({ phase: "idle", sharer: null,
      ended: { reason: "stream_ended", sharer: peer, seq: 1 } });
    await vi.advanceTimersByTimeAsync(30_000);
    lease.update(screenOf("2"));
    // The wall clock steps back, so the 750 ms wait ends 1 ms before its moment.
    vi.setSystemTime(Date.now() - 1);
    await vi.advanceTimersByTimeAsync(750);
    expect(f.screen.watch).toHaveBeenCalledTimes(2);
    expect(f.runtime.getSnapshot().mode).toBe("screen");
    lease.release(); await settle();
  } finally { vi.useRealTimers(); vi.restoreAllMocks(); }
});

it("arms a timer for a second restart while the first one's timer is pending", async () => {
  vi.useFakeTimers();
  vi.spyOn(Math, "random").mockReturnValue(0.5);
  try {
    const f = fixture(), [first, second] = f.session.participants as [StreamPeer, StreamPeer];
    const screens = (a: string, b: string) => ({ ...f.session, streams: f.session.streams.map(
      (stream, i) => i < 2 ? { ...stream, info: { source: "screen" as const,
        generation: i === 0 ? a : b } } : stream) }) as CallMediaSession;
    const end = async (sharer: StreamPeer, seq: number) => {
      f.screen.emit({ phase: "idle", sharer: null,
        ended: { reason: "stream_ended", sharer, seq } });
      await settle();
    };
    const lease = await enter(f, screens("1", "1"));
    expect(await f.runtime.watchScreen(first)).toBe(true);
    await end(first, 1);
    lease.update(screens("2", "1"));
    // Before the first restart's 750 ms wait ends, the reader watches someone else.
    await vi.advanceTimersByTimeAsync(100);
    expect(await f.runtime.watchScreen(second)).toBe(true);
    await end(second, 2);
    lease.update(screens("2", "2"));
    await vi.advanceTimersByTimeAsync(749);
    expect(f.screen.watch).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(f.screen.watch).toHaveBeenCalledTimes(3);
    expect(vi.mocked(f.screen.watch).mock.calls[2]![0]).toEqual(second);
    expect(f.runtime.getSnapshot().mode).toBe("screen");
    lease.release(); await settle();
  } finally { vi.useRealTimers(); vi.restoreAllMocks(); }
});

it("takes a new stream that was announced before the watched one ended", async () => {
  vi.useFakeTimers();
  try {
    const f = fixture(), peer = f.session.participants[0]!;
    const screens = (...generations: string[]) => ({ ...f.session, streams: [
      ...generations.map(generation => ({ sharer: peer,
        info: { source: "screen", generation } }) as AnnouncedStream),
      ...f.session.streams.slice(1)] }) as CallMediaSession;
    const lease = await enter(f, screens("1"));
    expect(await f.runtime.watchScreen(peer)).toBe(true);
    f.screen.emit({ info: { generation: "1" } as never });
    lease.update(screens("1", "2"));
    await settle();
    const asked = vi.mocked(f.screen.watch).mock.calls.length;
    f.screen.emit({ phase: "idle", sharer: null,
      ended: { reason: "stream_ended", sharer: peer, seq: 1 } });
    await vi.advanceTimersByTimeAsync(1_500);
    expect(f.screen.watch).toHaveBeenCalledTimes(asked + 1);
    expect(f.runtime.getSnapshot().mode).toBe("screen");
    lease.release(); await settle();
  } finally { vi.useRealTimers(); }
});

it("shows a refused camera page as unavailable and asks for it again after 15 s", async () => {
  vi.useFakeTimers();
  try {
    const f = fixture();
    let refuse = true;
    const prepareReception = vi.fn(async (peers: readonly unknown[]) => {
      if (peers.length > 0 && refuse) { refuse = false; throw new Error("refused"); }
    });
    const lease = await enter(f, { ...f.session, prepareReception });
    const reasons = () => f.runtime.getSnapshot().cameras.map(camera => camera.reason);
    const opened = () => f.controllers.slice(1).map(c => vi.mocked(c.watch).mock.calls.length);
    expect(reasons()).toEqual(["unavailable", "unavailable"]);
    expect(opened()).toEqual([0, 0]);
    await vi.advanceTimersByTimeAsync(14_999);
    expect(opened()).toEqual([0, 0]);
    await vi.advanceTimersByTimeAsync(1);
    expect(reasons()).toEqual([null, null]);
    expect(opened()).toEqual([1, 1]);
    lease.release(); await settle();
  } finally { vi.useRealTimers(); }
});

it.each([true, false])(
  "says the camera stopped in the background only when it was still shared (%s)", async shared => {
    const f = fixture("en", () => shared);
    f.runtime.setVisible(true);
    const lease = f.runtime.enter({ ...f.session, ready: false, granted: true });
    lease.update({ ...f.session, granted: true });
    await settle();
    expect(f.start).toHaveBeenCalledTimes(1);
    // A camera that ended by itself (unplugged, revoked) leaves the capture's bookkeeping set.
    f.runtime.setVisible(false);
    f.runtime.setVisible(true);
    const told = f.notify.mock.calls.some(([notice]) => notice.key === "camera-background");
    expect(told).toBe(shared);
    lease.release(); await settle();
  },
);

it("keeps a screen watched from another window's stage hold across call updates", async () => {
  const f = fixture(), peer = f.session.participants[0]!;
  const session = { ...f.session, streams: f.session.streams.map((stream, i) =>
    i === 0 ? { ...stream, info: { ...stream.info, source: "screen" as const } } : stream) };
  f.hideStage();
  const lease = await enter(f, session);
  // A Workspace window holds the call's stage while it asks for the screen and shows it.
  const release = f.runtime.holdStage(session.requestKey);
  expect(await f.runtime.watchScreen(peer)).toBe(true);
  const stops = vi.mocked(f.screen.stop).mock.calls.length;
  for (let i = 0; i < 3; i++) { lease.update({ ...session }); await settle(); }
  expect(f.screen.stop).toHaveBeenCalledTimes(stops);
  expect(f.screen.getState().phase).toBe("watching");
  expect(f.runtime.getSnapshot().mode).toBe("screen");
  release(); await settle();
  expect(f.screen.stop).toHaveBeenCalledTimes(stops + 1);
  lease.release(); await settle();
});

it.each([
  ["scoped_no_stream_access", "cameraNotAllowed"], ["scoped_internal", "cameraFailed"],
] as const)(
  "names a camera hint refused with %s", async (code, title) => {
    const f = fixture();
    const synchronizeCamera = vi.fn(async (on: boolean) => { if (on) throw { code }; });
    f.runtime.setVisible(true);
    const lease = f.runtime.enter({ ...f.session, ready: false, granted: true, synchronizeCamera });
    lease.update({ ...f.session, granted: true, synchronizeCamera });
    await settle();
    expect(f.start).not.toHaveBeenCalled();
    expect(f.notify).toHaveBeenCalledWith(expect.objectContaining({ title: f.text[title] }));
    lease.release(); await settle();
  },
);

it("opens a 1:1 screen share on its own once per generation", async () => {
  const f = fixture(), peer = f.session.participants[0]!;
  const screen = (generation: string): CallMediaSession => ({
    ...f.session, autoWatchScreen: true, cap: 1, participants: [peer],
    streams: [{ sharer: peer, info: { source: "screen", generation } }] as AnnouncedStream[],
  });
  const lease = await enter(f, screen("1"));
  await settle();
  expect(f.screen.watch).toHaveBeenCalledTimes(1);
  expect(f.runtime.getSnapshot().mode).toBe("screen");
  f.runtime.showCameras();
  await settle();
  expect(f.runtime.getSnapshot().mode).toBe("cameras");
  // Closing the same stream stays closed; a new one opens on its own.
  lease.update(screen("1")); await settle();
  expect(f.screen.watch).toHaveBeenCalledTimes(1);
  lease.update(screen("2")); await settle();
  expect(f.screen.watch).toHaveBeenCalledTimes(2);
  expect(f.runtime.getSnapshot().mode).toBe("screen");
  lease.release(); await settle();
});
