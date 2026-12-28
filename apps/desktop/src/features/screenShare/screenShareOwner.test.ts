import { describe, expect, it, vi } from "vitest";

import type { ScreenShareState } from "../../bridge/screenShareBridge";

import { createScreenShareOwner, type ScreenShareOwnerDependencies } from "./screenShareOwner";
import { NO_SCREEN_SHARE, createScreenShareStore } from "./screenShareStore";

const AIKO = { accountId: "account-aiko", deviceId: "device-aiko" };

function announced(...sharers: (typeof AIKO)[]): ScreenShareState {
  return {
    live: [],
    watching: [],
    streams: sharers.map((sharer) => ({
      sharer, track: "screen",
      info: { generation: "9", sound: false,
        encodings: [{ id: 0, codec: "vp8", width: 1_280, height: 720, fps: 30,
          bitrateKbps: 2500, temporalLayers: 0 }] },
    })),
  };
}

function setup() {
  const store = createScreenShareStore();
  let onChanged: (state: ScreenShareState) => void = () => {};
  let readAnswer: (state: ScreenShareState) => void = () => {};
  const unlisten = vi.fn();
  const dependencies: ScreenShareOwnerDependencies = {
    store,
    readState: () => new Promise((resolve) => (readAnswer = resolve)),
    listen(handler) {
      onChanged = handler;
      return Promise.resolve(unlisten);
    },
    stopOrphans: vi.fn(() => Promise.resolve()),
    endAll: vi.fn(),
  };
  const owner = createScreenShareOwner(dependencies);
  return {
    owner,
    store,
    dependencies,
    unlisten,
    emit: (state: ScreenShareState) => onChanged(state),
    answer: (state: ScreenShareState) => readAnswer(state),
  };
}

async function flush() {
  for (let index = 0; index < 6; index += 1) await Promise.resolve();
}

describe("the screen share owner", () => {
  it("stops what an earlier page left behind, reads the state once the subscription stands", async () => {
    const world = setup();
    world.owner.start();
    await flush();
    expect(world.dependencies.stopOrphans).toHaveBeenCalledOnce();
    world.answer(announced(AIKO));
    await flush();
    expect(world.store.getState().state.streams.map((stream) => stream.sharer)).toEqual([AIKO]);
  });

  it("keeps an event that arrives while the read is on its way", async () => {
    const world = setup();
    world.owner.start();
    await flush();
    world.emit(announced(AIKO));
    world.answer(NO_SCREEN_SHARE);
    await flush();
    expect(world.store.getState().state.streams).toHaveLength(1);
  });

  it("follows every event after the read", async () => {
    const world = setup();
    world.owner.start();
    await flush();
    world.answer(NO_SCREEN_SHARE);
    await flush();
    world.emit(announced(AIKO));
    expect(world.store.getState().state.streams).toHaveLength(1);
    world.emit(NO_SCREEN_SHARE);
    expect(world.store.getState().state.streams).toHaveLength(0);
  });

  it("stops listening, and ends this page's share and watch, when it stops", async () => {
    const world = setup();
    world.owner.start();
    await flush();
    world.owner.stop();
    expect(world.unlisten).toHaveBeenCalledOnce();
    expect(world.dependencies.endAll).toHaveBeenCalledOnce();
    world.owner.stop();
    expect(world.dependencies.endAll).toHaveBeenCalledOnce();
  });

  it("starts anew for another account: the old state and the old share go", async () => {
    const world = setup();
    world.owner.start();
    await flush();
    world.emit(announced(AIKO));
    world.owner.start();
    expect(world.dependencies.endAll).toHaveBeenCalledOnce();
    expect(world.store.getState().state).toEqual(NO_SCREEN_SHARE);
  });

  it("drops an answer that comes after it stopped", async () => {
    const world = setup();
    world.owner.start();
    await flush();
    world.owner.stop();
    world.answer(announced(AIKO));
    await flush();
    expect(world.store.getState().state).toEqual(NO_SCREEN_SHARE);
  });

  it("unlistens at once when it stopped before the subscription stood", async () => {
    const store = createScreenShareStore();
    const unlisten = vi.fn();
    let settle: (stop: () => void) => void = () => {};
    const owner = createScreenShareOwner({
      store,
      readState: () => new Promise(() => undefined),
      listen: () => new Promise((resolve) => (settle = resolve)),
      stopOrphans: () => Promise.resolve(),
      endAll: () => undefined,
    });
    owner.start();
    owner.stop();
    settle(unlisten);
    await flush();
    expect(unlisten).toHaveBeenCalledOnce();
  });

  it("reads the host state again on resume without undoing a newer event", async () => {
    const store = createScreenShareStore();
    let onChanged: (state: ScreenShareState) => void = () => {};
    const answers: Array<(state: ScreenShareState) => void> = [];
    const owner = createScreenShareOwner({
      store,
      readState: () => new Promise((resolve) => answers.push(resolve)),
      listen: (handler) => {
        onChanged = handler;
        return Promise.resolve(() => undefined);
      },
      stopOrphans: () => Promise.resolve(),
      endAll: () => undefined,
    });
    owner.start();
    await flush();
    answers[0]?.(NO_SCREEN_SHARE);
    await flush();
    owner.refresh();
    expect(answers).toHaveLength(2);
    onChanged(announced(AIKO));
    answers[1]?.(NO_SCREEN_SHARE);
    await flush();
    expect(store.getState().state.streams.map((stream) => stream.sharer)).toEqual([AIKO]);
  });

  it("goes on when the orphans cannot be stopped", async () => {
    const world = setup();
    (world.dependencies.stopOrphans as ReturnType<typeof vi.fn>).mockRejectedValueOnce({
      code: "app_locked",
    });
    world.owner.start();
    await flush();
    world.emit(announced(AIKO));
    expect(world.store.getState().state.streams).toHaveLength(1);
  });
});
