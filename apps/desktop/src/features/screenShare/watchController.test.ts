import { describe, expect, it, vi } from "vitest";

import type {
  ScreenShareCodec,
  StreamInfo,
  StreamPeer,
  ViewerFrame,
  WatchEndReason,
  WatchHandle,
  WatchHandlers,
} from "../../bridge/screenShareBridge";

import type { StreamDecoder, StreamDecoderHooks } from "./streamDecoder";
import {
  ENDED_LINGER_MS,
  ENDED_STAGE_LINGER_MS,
  watchStageShown,
  HIDDEN_PAUSE_MS,
  NOTICE_MAX_MS,
  NOTICE_MIN_MS,
  UNREACHABLE_GIVE_UP_MS,
  UNREACHABLE_RETRY_MS,
  createWatchController,
  samePeer,
  type WatchControllerDependencies,
} from "./watchController";

// The controller runs against fakes for everything the webview and the bridge would do: a share
// that answers when the test says, a decode worker that records what it is told, a clock, and a
// window that can be hidden.

const AIKO: StreamPeer = { accountId: "account-aiko", deviceId: "device-aiko" };
const KENJI: StreamPeer = { accountId: "account-kenji", deviceId: "device-kenji" };

const INFO: StreamInfo = {
  generation: "77",
  sound: false,
  encodings: [{ id: 0, codec: "vp8", width: 1_280, height: 720, fps: 30,
    bitrateKbps: 2500, temporalLayers: 0 }],
};

class FakeDecoder implements StreamDecoder {
  attached: unknown[] = [];
  configured: StreamInfo[] = [];
  decoded: ViewerFrame[] = [];
  closed = false;
  constructor(public hooks: StreamDecoderHooks) {}
  attachCanvas(canvas: HTMLCanvasElement) {
    this.attached.push(canvas);
  }
  configure(info: StreamInfo) {
    this.configured.push(info);
  }
  decode(frame: ViewerFrame) {
    this.decoded.push(frame);
  }
  close() {
    this.closed = true;
  }
}

interface FakeWatch {
  sharer: StreamPeer;
  decoders: readonly ScreenShareCodec[];
  h264Level: number;
  handlers: WatchHandlers;
  handle: WatchHandle & {
    setWant: ReturnType<typeof vi.fn>;
    requestKeyframe: ReturnType<typeof vi.fn>;
    reportDecoder: ReturnType<typeof vi.fn>;
    stop: ReturnType<typeof vi.fn>;
  };
}

function frame(sequence: number, keyframe = false): ViewerFrame {
  return {
    keyframe,
    codec: "vp8",
    track: "screen",
    encoding: 0,
    temporal: 0,
    generation: 77n,
    sequence,
    timestampUs: sequence * 33_000,
    captureUnixUs: 0,
    message: new ArrayBuffer(40),
    payloadOffset: 40,
  };
}

function setup(options: { live?: boolean; random?: () => number; decoders?: WatchControllerDependencies["decoders"] } = {}) {
  let now = 0;
  const timers: { id: number; at: number; callback: () => void }[] = [];
  let timerIds = 0;
  const decoders: FakeDecoder[] = [];
  const watches: FakeWatch[] = [];
  const visibility: (() => void)[] = [];
  let visible = true;
  let live = options.live ?? true;
  const callListeners: (() => void)[] = [];
  let call: string | null = "voice:space:channel";
  /** What the next `watch` does: answer with a handle, or fail with a code, or wait. */
  let script: (call: { sharer: StreamPeer; index: number }) => Promise<void> | void = () =>
    undefined;
  const liveChecks: StreamPeer[] = [];
  const dependencies: WatchControllerDependencies = {
    track: "screen",
    decoders: options.decoders ?? (async () => ["h264_annexb", "vp8"]),
    h264Level: async () => 51,
    async watch(sharer, decodersOffered, h264Level, handlers) {
      await script({ sharer, index: watches.length });
      const handle = {
        sharer,
        setWant: vi.fn(() => Promise.resolve()),
        requestKeyframe: vi.fn(() => Promise.resolve()),
        reportDecoder: vi.fn(),
        stop: vi.fn(() => Promise.resolve()),
      } as FakeWatch["handle"];
      watches.push({ sharer, decoders: decodersOffered, h264Level, handlers, handle });
      return handle;
    },
    createDecoder(hooks) {
      const decoder = new FakeDecoder(hooks);
      decoders.push(decoder);
      return decoder;
    },
    createCanvas: () => ({ hidden: true }) as unknown as HTMLCanvasElement,
    async isSharerLive(sharer) {
      liveChecks.push(sharer);
      return live;
    },
    onCallChange(listener) {
      callListeners.push(listener);
      return ()=>{const at=callListeners.indexOf(listener);if(at>=0)callListeners.splice(at,1);};
    },
    callKey: () => call,
    windowVisible: () => visible,
    onWindowVisibility(listener) {
      visibility.push(listener);
      return () => void visibility.splice(visibility.indexOf(listener), 1);
    },
    errorCode: (error) => (error as { code?: string }).code ?? "unknown",
    now: () => now,
    random: options.random ?? (() => 0),
    setTimeout(callback, ms) {
      timerIds += 1;
      timers.push({ id: timerIds, at: now + ms, callback });
      return timerIds;
    },
    clearTimeout(id) {
      const at = timers.findIndex((timer) => timer.id === id);
      if (at !== -1) timers.splice(at, 1);
    },
  };
  const controller = createWatchController(dependencies);
  const advance = async (ms: number) => {
    const until = now + ms;
    await flush();
    for (;;) {
      const due = timers.filter((timer) => timer.at <= until).sort((a, b) => a.at - b.at)[0];
      if (due === undefined) break;
      timers.splice(timers.indexOf(due), 1);
      now = Math.max(now, due.at);
      due.callback();
      await flush();
    }
    now = until;
    await flush();
  };
  return {
    dependencies,
    controller,
    decoders,
    watches,
    liveChecks,
    advance,
    setScript(next: typeof script) {
      script = next;
    },
    setLive(value: boolean) {
      live = value;
    },
    setCall(value: string | null) {
      call = value;
      for(const listener of [...callListeners])listener();
    },
    callWatchers: () => callListeners.length,
    setVisible(value: boolean) {
      visible = value;
      for (const listener of [...visibility]) listener();
    },
    pendingTimers: () => timers.length,
    visibilityWatchers: () => visibility.length,
  };
}

async function flush() {
  for (let index = 0; index < 8; index += 1) await Promise.resolve();
}

/** Starts a watch of `sharer` and lets it settle. */
async function started(sharer: StreamPeer = AIKO) {
  const world = setup();
  const result = await world.controller.watch(sharer);
  expect(result).toEqual({ ok: true });
  return world;
}

describe("starting a watch", () => {
  it("asks the sharer to send, with the decoders this device has", async () => {
    const { controller, watches } = setup();
    const promise = controller.watch(AIKO);
    expect(controller.getState()).toMatchObject({ phase: "starting", sharer: AIKO });
    await promise;
    expect(watches).toHaveLength(1);
    expect(watches[0]?.sharer).toEqual(AIKO);
    expect(watches[0]?.decoders).toEqual(["h264_annexb", "vp8"]);
    expect(watches[0]?.h264Level).toBe(51);
    expect(controller.getState()).toMatchObject({
      phase: "watching",
      sharer: AIKO,
      playing: false,
      size: null,
      notice: null,
      ended: null,
    });
  });

  it("gives the worker a canvas of its own before the stage has one", async () => {
    const { decoders } = await started();
    expect(decoders).toHaveLength(1);
    expect(decoders[0]?.attached).toHaveLength(1);
  });

  it("configures the decoder from the stream's info and hands it every frame in order", async () => {
    const { controller, decoders, watches } = await started();
    const handlers = watches[0]!.handlers;
    handlers.onInfo(INFO);
    handlers.onFrame(frame(1, true));
    handlers.onFrame(frame(2));
    expect(decoders[0]?.configured).toEqual([INFO]);
    expect(decoders[0]?.decoded.map((each) => each.sequence)).toEqual([1, 2]);
    expect(controller.getState().info).toEqual(INFO);
  });

  it("plays once a picture is drawn, and knows its size", async () => {
    const { controller, decoders } = await started();
    expect(controller.getState().playing).toBe(false);
    decoders[0]?.hooks.onSize({ width: 1_280, height: 720 });
    expect(controller.getState()).toMatchObject({
      playing: true,
      size: { width: 1_280, height: 720 },
    });
  });

  it("asks the share for a keyframe and reports the decoder's queue when the worker says so", async () => {
    const { decoders, watches } = await started();
    decoders[0]?.hooks.onKeyframeNeeded();
    decoders[0]?.hooks.onQueue(2);
    expect(watches[0]?.handle.requestKeyframe).toHaveBeenCalledOnce();
    expect(watches[0]?.handle.reportDecoder).toHaveBeenCalledWith(2);
  });

  it("uses the stage's canvas of the session, and no canvas of an old one", async () => {
    const { controller, decoders } = await started();
    const session = controller.getState().session;
    const stage = { stage: true, isConnected:true, remove:vi.fn() } as unknown as HTMLCanvasElement;
    controller.attachCanvas(stage, session - 1);
    expect(decoders[0]?.attached).toHaveLength(1);
    controller.attachCanvas(stage, session);
    expect(decoders[0]?.attached).toHaveLength(2);
    expect(decoders[0]?.attached[1]).toBe(stage);
  });

  it("gives the backend's refusal back and stays idle", async () => {
    const { controller, decoders, setScript } = setup();
    setScript(() => Promise.reject({ code: "screen_share_blocked" }));
    const result = await controller.watch(AIKO);
    expect(result).toEqual({ ok: false, reason: "backend", code: "screen_share_blocked" });
    expect(controller.getState()).toMatchObject({ phase: "idle", sharer: null, ended: null });
    expect(decoders).toHaveLength(0);
  });

  it("gives the failure of the decoder lookup back too", async () => {
    const world = setup();
    const failing = createWatchController({
      track: "screen",
      decoders: () => Promise.reject({ code: "screen_share_settings_unavailable" }),
      h264Level: async () => 0,
      watch: () => Promise.reject(new Error("not reached")),
      createDecoder: () => new FakeDecoder({} as StreamDecoderHooks),
      createCanvas: () => ({}) as HTMLCanvasElement,
      isSharerLive: async () => false,
      onCallChange: () => () => undefined,
      callKey: () => null,
      windowVisible: () => true,
      onWindowVisibility: () => () => undefined,
      errorCode: (error) => (error as { code: string }).code,
      now: () => 0,
      random: () => 0,
      setTimeout: () => 0,
      clearTimeout: () => undefined,
    });
    expect(await failing.watch(AIKO)).toEqual({
      ok: false,
      reason: "backend",
      code: "screen_share_settings_unavailable",
    });
    expect(world.controller.getState().phase).toBe("idle");
  });
});

describe("clicking Watch more than once", () => {
  it("takes a second click on the sharer already being reached for nothing", async () => {
    const { controller, watches, setScript } = setup();
    let release = () => {};
    setScript(() => new Promise<void>((resolve) => (release = resolve)));
    const first = controller.watch(AIKO);
    const second = await controller.watch(AIKO);
    expect(second).toEqual({ ok: true });
    await flush();
    release();
    expect(await first).toEqual({ ok: true });
    expect(watches).toHaveLength(1);
  });

  it("takes a click on the sharer already watched for nothing", async () => {
    const { controller, watches } = await started();
    expect(await controller.watch(AIKO)).toEqual({ ok: true });
    expect(watches).toHaveLength(1);
  });

  it("lets the last click win: the first watch is stopped, and one under way is cancelled", async () => {
    const world = setup();
    await world.controller.watch(AIKO);
    const first = world.watches[0]!;
    const kenji = await world.controller.watch(KENJI);
    expect(kenji).toEqual({ ok: true });
    expect(first.handle.stop).toHaveBeenCalledOnce();
    expect(world.decoders[0]?.closed).toBe(true);
    expect(world.controller.getState()).toMatchObject({ phase: "watching", sharer: KENJI });

    let release = () => {};
    world.setScript(({ index }) =>
      index === 2 ? new Promise<void>((resolve) => (release = resolve)) : undefined,
    );
    const slow = world.controller.watch(AIKO);
    await flush();
    const quick = world.controller.watch(KENJI);
    release();
    expect(await slow).toEqual({ ok: false, reason: "cancelled" });
    expect(await quick).toEqual({ ok: true });
    expect(world.controller.getState()).toMatchObject({ phase: "watching", sharer: KENJI });
    // The watch of Aiko that came in late was stopped again at once.
    const late = world.watches.find((each) => samePeer(each.sharer, AIKO) && each !== first);
    expect(late?.handle.stop).toHaveBeenCalledOnce();
  });
});

describe("stopping", () => {
  it("stops the watch, closes the worker and forgets the sharer", async () => {
    const { controller, decoders, watches } = await started();
    await controller.stop();
    expect(watches[0]?.handle.stop).toHaveBeenCalledOnce();
    expect(decoders[0]?.closed).toBe(true);
    expect(controller.getState()).toMatchObject({ phase: "idle", sharer: null, ended: null });
  });

  it("takes back a watch that is under way, and stops the one it got", async () => {
    const { controller, watches, setScript } = setup();
    let release = () => {};
    setScript(() => new Promise<void>((resolve) => (release = resolve)));
    const pending = controller.watch(AIKO);
    await flush();
    await controller.stop();
    release();
    expect(await pending).toEqual({ ok: false, reason: "cancelled" });
    expect(watches[0]?.handle.stop).toHaveBeenCalledOnce();
    expect(controller.getState().phase).toBe("idle");
  });

  it("is nothing where nothing is watched, however often it is asked", async () => {
    const { controller } = setup();
    await controller.stop();
    await controller.stop();
    expect(controller.getState().phase).toBe("idle");
  });
});

describe("a sharer without a link yet", () => {
  it("asks again while the link is coming up, then goes on", async () => {
    const { controller, watches, setScript, advance } = setup();
    let failures = 0;
    setScript(() => {
      failures += 1;
      if (failures > 2) return undefined;
      return Promise.reject({ code: "screen_share_sharer_unreachable" });
    });
    const pending = controller.watch(AIKO);
    await flush();
    expect(controller.getState().phase).toBe("starting");
    await advance(UNREACHABLE_RETRY_MS);
    await advance(UNREACHABLE_RETRY_MS);
    expect(await pending).toEqual({ ok: true });
    expect(failures).toBe(3);
    expect(watches).toHaveLength(1);
  });

  it("gives up after a while with the backend's answer", async () => {
    const { controller, setScript, advance } = setup();
    setScript(() => Promise.reject({ code: "screen_share_sharer_unreachable" }));
    const pending = controller.watch(AIKO);
    await advance(UNREACHABLE_GIVE_UP_MS + UNREACHABLE_RETRY_MS);
    expect(await pending).toEqual({
      ok: false,
      reason: "backend",
      code: "screen_share_sharer_unreachable",
    });
    expect(controller.getState().phase).toBe("idle");
  });

  it("stops asking when the person stops", async () => {
    const { controller, setScript, advance } = setup();
    let asked = 0;
    setScript(() => {
      asked += 1;
      return Promise.reject({ code: "screen_share_sharer_unreachable" });
    });
    const pending = controller.watch(AIKO);
    await flush();
    await controller.stop();
    await advance(UNREACHABLE_RETRY_MS * 3);
    expect(await pending).toEqual({ ok: false, reason: "cancelled" });
    expect(asked).toBe(1);
  });
});

describe("the video, while the stage shows and while it does not", () => {
  it("asks the sharer to stop sending ten seconds after no stage shows, and to send again at once", async () => {
    const { controller, watches, advance } = await started();
    const handle = watches[0]!.handle;
    const release = controller.holdStage();
    expect(handle.setWant).not.toHaveBeenCalled();
    release();
    await advance(HIDDEN_PAUSE_MS - 1);
    expect(handle.setWant).not.toHaveBeenCalled();
    await advance(1);
    expect(handle.setWant).toHaveBeenLastCalledWith(expect.objectContaining({ encoding: null }));
    expect(controller.getState().video).toBe(false);
    controller.holdStage();
    expect(handle.setWant).toHaveBeenLastCalledWith(expect.objectContaining({ encoding: 0 }));
    expect(controller.getState().video).toBe(true);
  });

  it("does not pause when a stage shows again within the ten seconds", async () => {
    const { controller, watches, advance } = await started();
    const release = controller.holdStage();
    release();
    await advance(HIDDEN_PAUSE_MS - 1_000);
    controller.holdStage();
    await advance(HIDDEN_PAUSE_MS * 2);
    expect(watches[0]?.handle.setWant).not.toHaveBeenCalled();
    expect(controller.getState().video).toBe(true);
  });

  it("keeps the video while any of two stages shows", async () => {
    const { controller, watches, advance } = await started();
    const first = controller.holdStage();
    const second = controller.holdStage();
    first();
    first();
    await advance(HIDDEN_PAUSE_MS * 2);
    expect(watches[0]?.handle.setWant).not.toHaveBeenCalled();
    second();
    await advance(HIDDEN_PAUSE_MS);
    expect(watches[0]?.handle.setWant).toHaveBeenLastCalledWith(expect.objectContaining({ encoding: null }));
  });

  it("pauses for a hidden window even while a stage is held, and resumes when it is back", async () => {
    const { controller, watches, advance, setVisible } = await started();
    controller.holdStage();
    setVisible(false);
    await advance(HIDDEN_PAUSE_MS);
    expect(watches[0]?.handle.setWant).toHaveBeenLastCalledWith(expect.objectContaining({ encoding: null }));
    setVisible(true);
    expect(watches[0]?.handle.setWant).toHaveBeenLastCalledWith(expect.objectContaining({ encoding: 0 }));
  });

  it("pauses a watch that started with no stage, and stops watching the window when it ends", async () => {
    const world = await started();
    await world.advance(HIDDEN_PAUSE_MS);
    expect(world.watches[0]?.handle.setWant).toHaveBeenLastCalledWith(expect.objectContaining({ encoding: null }));
    expect(world.visibilityWatchers()).toBe(1);
    await world.controller.stop();
    expect(world.visibilityWatchers()).toBe(0);
    expect(world.pendingTimers()).toBe(0);
  });
});

describe("the notices of a watch", () => {
  it("shows Reconnecting on the stage and Catching up only as the badge's dot, and clears them at the next keyframe after the minimum", async () => {
    const { controller, watches, advance } = await started();
    const handlers = watches[0]!.handlers;
    handlers.onNotice("catching_up");
    expect(controller.getState()).toMatchObject({ notice: null, catchingUp: true });
    handlers.onFrame(frame(1, true));
    expect(controller.getState().catchingUp).toBe(true);
    await advance(NOTICE_MIN_MS);
    handlers.onFrame(frame(2));
    expect(controller.getState().catchingUp).toBe(true);
    handlers.onFrame(frame(3, true));
    expect(controller.getState()).toMatchObject({ notice: null, catchingUp: false });
    handlers.onNotice("reconnecting");
    expect(controller.getState().notice).toBe("reconnecting");
  });

  it("clears a notice after a while when only delta frames come", async () => {
    const { controller, watches, advance } = await started();
    const handlers = watches[0]!.handlers;
    handlers.onNotice("catching_up");
    await advance(NOTICE_MAX_MS - 1);
    handlers.onFrame(frame(1));
    expect(controller.getState().catchingUp).toBe(true);
    await advance(1);
    handlers.onFrame(frame(2));
    expect(controller.getState().catchingUp).toBe(false);
  });
});

describe("why a watch ended", () => {
  const news: WatchEndReason[] = [
    "stream_ended",
    "full",
    "not_live",
    "unsupported_codec",
    "unavailable",
    "blocked",
    "app_locked",
  ];

  it.each(news)("tells %s", async (reason) => {
    const { controller, decoders, watches } = await started();
    watches[0]?.handlers.onEnded(reason);
    expect(decoders[0]?.closed).toBe(true);
    expect(controller.getState()).toMatchObject({
      phase: "idle",
      sharer: null,
      ended: { sharer: AIKO, reason, seq: 1 },
    });
  });

  it.each<WatchEndReason>(["stopped", "call_left"])("does not tell %s", async (reason) => {
    const { controller, watches } = await started();
    watches[0]?.handlers.onEnded(reason);
    expect(controller.getState()).toMatchObject({ phase: "idle", ended: null });
  });

  it("numbers the endings, so a notice for each shows once", async () => {
    const world = await started();
    world.watches[0]?.handlers.onEnded("stream_ended");
    await world.controller.watch(KENJI);
    world.watches[1]?.handlers.onEnded("full");
    expect(world.controller.getState().ended).toMatchObject({ reason: "full", seq: 2 });
  });

  it("forgets the reason when it is dismissed, after a while and at the next watch", async () => {
    const world = await started();
    world.watches[0]?.handlers.onEnded("stream_ended");
    world.controller.dismissEnded();
    expect(world.controller.getState().ended).toBeNull();

    await world.controller.watch(KENJI);
    world.watches[1]?.handlers.onEnded("stream_ended");
    await world.advance(ENDED_LINGER_MS - 1);
    expect(world.controller.getState().ended).not.toBeNull();
    await world.advance(1);
    expect(world.controller.getState().ended).toBeNull();

    world.watches[1]?.handlers.onEnded("stream_ended");
    world.watches[1]?.handlers.onEnded("full");
    await world.controller.watch(AIKO);
    expect(world.controller.getState().ended).toBeNull();
  });

  it("ignores what a watch that is over still tells", async () => {
    const { controller, decoders, watches } = await started();
    const handlers = watches[0]!.handlers;
    handlers.onEnded("stream_ended");
    handlers.onInfo(INFO);
    handlers.onFrame(frame(1, true));
    handlers.onNotice("reconnecting");
    handlers.onEnded("full");
    expect(decoders[0]?.decoded).toEqual([]);
    expect(controller.getState()).toMatchObject({ notice: null, info: null });
    expect(controller.getState().ended?.reason).toBe("stream_ended");
  });

  it("ends a stream this device cannot play, and stops the watch", async () => {
    const { controller, decoders, watches } = await started();
    decoders[0]?.hooks.onFailed("unsupported");
    expect(watches[0]?.handle.stop).toHaveBeenCalledOnce();
    expect(decoders[0]?.closed).toBe(true);
    expect(controller.getState().ended).toMatchObject({ reason: "unsupported_codec" });
  });

  it("ends a stream whose decoder keeps failing", async () => {
    const { controller, decoders } = await started();
    decoders[0]?.hooks.onFailed("decode_error");
    expect(controller.getState().ended).toMatchObject({ reason: "decode_failed" });
  });
});

describe("a lost link", () => {
  it("watches again once on its own when the sharer is still live", async () => {
    const world = await started();
    world.watches[0]?.handlers.onEnded("link_lost");
    expect(world.decoders[0]?.closed).toBe(true);
    expect(world.controller.getState()).toMatchObject({
      phase: "starting",
      sharer: AIKO,
      notice: "reconnecting",
      ended: null,
    });
    await flush();
    expect(world.liveChecks).toEqual([AIKO]);
    expect(world.watches).toHaveLength(2);
    expect(world.controller.getState()).toMatchObject({
      phase: "watching",
      notice: "reconnecting",
    });
    // The picture is back: nothing to say any more.
    world.decoders[1]?.hooks.onSize({ width: 1_280, height: 720 });
    expect(world.controller.getState()).toMatchObject({ playing: true, notice: null });
  });

  it("waits a random moment of up to 1.5 s first, so viewers lost together come back apart", async () => {
    for (const [random, wait] of [
      [0.5, 750],
      [0.999, 1_498],
    ] as const) {
      const world = setup({ random: () => random });
      await world.controller.watch(AIKO);
      world.watches[0]?.handlers.onEnded("link_lost");
      await flush();
      expect(world.watches).toHaveLength(1);
      expect(world.controller.getState()).toMatchObject({
        phase: "starting",
        notice: "reconnecting",
      });
      await world.advance(wait - 1);
      expect(world.watches).toHaveLength(1);
      await world.advance(1);
      expect(world.watches).toHaveLength(2);
    }
  });

  it("does not watch again when the person stops during the wait", async () => {
    const world = setup({ random: () => 0.5 });
    await world.controller.watch(AIKO);
    world.watches[0]?.handlers.onEnded("link_lost");
    await world.advance(100);
    await world.controller.stop();
    await world.advance(2_000);
    expect(world.watches).toHaveLength(1);
    expect(world.controller.getState().phase).toBe("idle");
  });

  it("tells the stream is gone when the sharer is not live any more", async () => {
    const world = await started();
    world.setLive(false);
    world.watches[0]?.handlers.onEnded("link_lost");
    await flush();
    expect(world.watches).toHaveLength(1);
    expect(world.controller.getState()).toMatchObject({
      phase: "idle",
      ended: { sharer: AIKO, reason: "link_lost" },
    });
  });

  it("does not chase a watch that was lost again before it drew anything", async () => {
    const world = await started();
    world.watches[0]?.handlers.onEnded("link_lost");
    await flush();
    world.watches[1]?.handlers.onEnded("link_lost");
    await flush();
    expect(world.watches).toHaveLength(2);
    expect(world.controller.getState().ended).toMatchObject({ reason: "link_lost" });
  });

  it("chases a watch that drew a picture before it was lost again", async () => {
    const world = await started();
    world.watches[0]?.handlers.onEnded("link_lost");
    await flush();
    world.decoders[1]?.hooks.onSize({ width: 1_280, height: 720 });
    world.watches[1]?.handlers.onEnded("link_lost");
    await flush();
    expect(world.watches).toHaveLength(3);
    expect(world.controller.getState().phase).toBe("watching");
  });

  it("tells the loss when the watch made again is refused", async () => {
    const world = await started();
    world.setScript(({ index }) =>
      index >= 1 ? Promise.reject({ code: "screen_share_not_live" }) : undefined,
    );
    world.watches[0]?.handlers.onEnded("link_lost");
    await flush();
    expect(world.controller.getState()).toMatchObject({
      phase: "idle",
      ended: { reason: "link_lost" },
    });
  });

  it("gives up the second try when the person stops meanwhile", async () => {
    const world = await started();
    let release = () => {};
    world.watches[0]?.handlers.onEnded("link_lost");
    world.setScript(() => new Promise<void>((resolve) => (release = resolve)));
    await flush();
    await world.controller.stop();
    release();
    await flush();
    expect(world.controller.getState().phase).toBe("idle");
    expect(world.controller.getState().ended).toBeNull();
  });

  it("gives up the second try when the person picks another sharer meanwhile", async () => {
    const world = await started();
    let release = () => {};
    world.watches[0]?.handlers.onEnded("link_lost");
    world.setScript(({ sharer }) =>
      samePeer(sharer, AIKO) ? new Promise<void>((resolve) => (release = resolve)) : undefined,
    );
    await flush();
    const kenji = await world.controller.watch(KENJI);
    release();
    await flush();
    expect(kenji).toEqual({ ok: true });
    expect(world.controller.getState()).toMatchObject({ phase: "watching", sharer: KENJI });
  });
});

describe("a stream that ended", () => {
  it("drops owned DOM frames at once and shows the ended stage only briefly", async () => {
    const world = setup();
    await world.controller.watch(AIKO);
    world.watches[0]?.handlers.onInfo(INFO);
    world.decoders[0]?.hooks.onSize({ width: 1280, height: 720 });
    const remove = vi.fn(), canvas = { isConnected: true, remove } as unknown as HTMLCanvasElement;
    world.controller.attachCanvas(canvas, world.controller.getState().session);
    const release = world.controller.holdStage();
    world.watches[0]?.handlers.onEnded("stream_ended");
    expect(remove).toHaveBeenCalledTimes(1);
    expect(world.decoders[0]?.closed).toBe(true);
    expect(world.controller.getState())
      .toMatchObject({ phase: "idle", playing: false, size: null, info: null });
    expect(watchStageShown(world.controller.getState())).toBe(true);
    world.decoders[0]?.hooks.onSize({ width: 999, height: 999 });
    world.watches[0]?.handlers.onFrame(frame(9));
    expect(world.controller.getState().playing).toBe(false);
    expect(world.decoders[0]?.decoded).toHaveLength(0);
    await world.advance(ENDED_STAGE_LINGER_MS);
    release();
    expect(watchStageShown(world.controller.getState())).toBe(false);
    expect(world.controller.getState().ended?.reason).toBe("stream_ended");
    expect(world.callWatchers()).toBe(0);
  });
});

it("stopping a pending retry releases its timer without waiting for the deadline", async () => {
  const world = setup();
  world.setScript(() => { throw { code: "screen_share_sharer_unreachable" }; });
  const starting = world.controller.watch(AIKO);
  await flush();
  expect(world.pendingTimers()).toBe(1);
  await world.controller.stop();
  expect(world.pendingTimers()).toBe(0);
  await expect(starting).resolves.toEqual({ ok: false, reason: "cancelled" });
});

it("drains a cancelled automatic open before another media mode can claim its peer", async () => {
  const world = await started();
  let release = () => {};
  world.setScript(() => new Promise<void>(resolve => { release = resolve; }));
  world.watches[0]!.handlers.onEnded("link_lost");
  await flush();
  await world.controller.stop();
  let done = false;
  const drained = world.controller.drained().then(() => { done = true; });
  await flush();
  expect(done).toBe(false);
  release();
  await drained;
  expect(world.watches[1]!.handle.stop).toHaveBeenCalledOnce();
  expect(world.decoders).toHaveLength(1);
});

it("stops the native watch when allocating its decoder fails", async () => {
  const world = setup();
  world.dependencies.createDecoder = () => { throw { code: "worker_failed" }; };
  await expect(world.controller.watch(AIKO)).resolves.toEqual({
    ok: false, reason: "backend", code: "screen_share_decode_failed",
  });
  expect(world.watches[0]!.handle.stop).toHaveBeenCalledOnce();
  expect(world.pendingTimers()).toBe(0);
  expect(world.visibilityWatchers()).toBe(0);
});

it.each(["full", "stream_ended", "not_live"] as const)(
  "lets an observer dispose %s without leaving notice resources", async reason => {
  const world = await started();
  world.watches[0]!.handlers.onInfo(INFO);
  const release = world.controller.subscribe(() => {
    if (world.controller.getState().ended) void world.controller.stop();
  });
  world.watches[0]!.handlers.onEnded(reason);
  await flush();
  expect(world.pendingTimers()).toBe(0);
  expect(world.visibilityWatchers()).toBe(0);
  expect(world.callWatchers()).toBe(0);
  expect(world.decoders[0]!.closed).toBe(true);
  release();
});
