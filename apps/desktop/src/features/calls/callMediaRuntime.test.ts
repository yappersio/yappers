import { expect, it, vi } from "vitest";
import { createCallMediaRuntime, startCallCameraCapture,
  type CallMediaSession } from "./callMediaRuntime";
import type { WatchController } from "../screenShare/watchController";
import type { AnnouncedStream } from "../../bridge/screenShareBridge";

function fixture() {
  let opening: Promise<{ ok: true }> | null = null;
  const controllers: WatchController[] = [];
  const controller = (): WatchController => {
    const pending = new Set<Promise<{ ok: true }>>();
    const fake = { stop: vi.fn(async () => {}), watch: vi.fn(() => {
      const result = opening ?? Promise.resolve({ ok: true as const });
      pending.add(result);
      void result.finally(() => pending.delete(result));
      return result;
    }), drained: async () => { await Promise.all([...pending]); },
    getState: () => ({ sharer: null }) } as unknown as WatchController;
    controllers.push(fake);
    return fake;
  };
  const screen = controller();
  const start = vi.fn(async (_current: () => boolean) => true);
  const stop = vi.fn(async () => {});
  const runtime = createCallMediaRuntime({ camera: controller, screen, start, stop });
  const streams = Array.from({ length: 5 }, (_, i) => ({
    sharer: { accountId: String(i), deviceId: "d" },
    info: { source: "camera", generation: "1" },
  })) as AnnouncedStream[];
  const session: CallMediaSession = { key: "account:join", ready: true, mayShare: true,
    granted: false, available: true, current: () => true, streams,
    participants: streams.map(s => s.sharer), cap: 2 };
  return { runtime, screen, controllers, start, stop, session,
    pendingOpen(value: Promise<{ ok: true }>) { opening = value; } };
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

it("releases all camera handles across repeated page and call lifetimes", async () => {
  const f = fixture();
  for (let i = 0; i < 50; i++) {
    const lease = f.runtime.enter({ ...f.session, key: `activation:${i}` });
    f.runtime.setVisible(true);
    await f.runtime.settled();
    f.runtime.setPage(1);
    await f.runtime.settled();
    lease.release();
    await f.runtime.settled();
    expect(f.runtime.getSnapshot().cameras).toHaveLength(0);
  }
  for (const controller of f.controllers) expect(controller.stop).toHaveBeenCalled();
  expect(f.start).not.toHaveBeenCalled();
});
