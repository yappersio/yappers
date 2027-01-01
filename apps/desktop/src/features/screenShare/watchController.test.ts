import { describe, expect, it, vi } from "vitest";

import type {
  MediaStats, StreamInfo, StreamPeer, ViewerFrame, WatchHandle, WatchHandlers, WatchWant,
} from "../../bridge/screenShareBridge";

import type { DecodeHost, DecodeDecoderOptions, StreamDecoder, StreamDecoderHooks } from "./streamDecoder";
import {
  createMediaRegistry,
  mediaKey,
  type MediaAsk,
  type MediaRegistryDependencies,
} from "./watchController";

// Minutes of a watch in steps of 100 ms: seconds of work on a busy machine.
vi.setConfig({ testTimeout: 60_000 });

const AIKO = { accountId: "account-aiko", deviceId: "device-aiko" };
const KENJI = { accountId: "account-kenji", deviceId: "device-kenji" };
const SCREEN = mediaKey(AIKO, "screen");
const CAMERA = mediaKey(AIKO, "camera");
const OTHER_CAMERA = mediaKey(KENJI, "camera");
const ASK: MediaAsk = { encoding: 0, maxTemporal: 1, maxHeight: 720 };

const info = (generation = "7"): StreamInfo => ({
  generation,
  sound: true,
  encodings: [{ id: 0, codec: "h264_annexb", width: 1_280, height: 720, fps: 30,
    bitrateKbps: 2_500, temporalLayers: 1 }],
});

interface FakeSubscription {
  peer: StreamPeer;
  track: "camera" | "screen";
  ask: WatchWant;
  decoders: readonly string[];
  h264Level: number;
  handlers: WatchHandlers;
  wants: WatchWant[];
  keyframes: number;
  stopped: boolean;
}

interface FakeDecoder {
  hooks: StreamDecoderHooks;
  options: DecodeDecoderOptions;
  configured: StreamInfo[];
  frames: unknown[];
  closed: boolean;
  attachCanvas(canvas: HTMLCanvasElement): void;
  attachOffscreen(canvas: OffscreenCanvas): void;
  configure(info: StreamInfo): void;
  decode(frame: unknown): void;
  detach(): Promise<OffscreenCanvas | null>;
  close(): void;
}

function harness(options: {
  subscribeError?: string | null;
  live?: boolean;
  /** How long the host takes to let a stopped watch go; until then it refuses another. */
  releaseMs?: number;
} = {}) {
  let now = 0;
  let nextTimer = 1;
  const timers = new Map<number, { at: number; callback: () => void }>();
  const subscriptions: FakeSubscription[] = [];
  const decoders: FakeDecoder[] = [];
  const hosts: DecodeHost[] = [];
  const canvases: Array<{ remove: ReturnType<typeof vi.fn> }> = [];
  let error: string | null = options.subscribeError ?? null;
  let live = options.live ?? true;
  let visible = true;
  let visibilityListener: (() => void) | null = null;
  /** What the host says of every watch: whether the sharer went past it, and where it is placed. */
  const host: { behind: boolean; depth: number | null; error: string | null } =
    { behind: false, depth: 1, error: null };
  const stats: MediaStats[] = [];
  const troubles: string[] = [];
  const deps: MediaRegistryDependencies = {
    decoders: async () => ["h264_annexb"],
    h264Level: async () => 42,
    subscribe: async (peer, track, ask, decoders, h264Level, handlers) => {
      if (error !== null) throw { code: error };
      if (options.releaseMs !== undefined && subscriptions.some(each => !each.stopped &&
        each.track === track && each.peer.deviceId === peer.deviceId)) {
        throw { code: "screen_share_already_watching" };
      }
      const subscription: FakeSubscription = { peer, track, ask, decoders, h264Level, handlers,
        wants: [], keyframes: 0, stopped: false };
      subscriptions.push(subscription);
      const handle: WatchHandle = {
        sharer: peer, track, subscription: subscriptions.length,
        setWant: async (want) => void subscription.wants.push(want),
        requestDraw: async () => undefined,
        sendStroke: () => undefined,
        requestControl: async () => undefined,
        sendControlInput: () => undefined,
        releaseControl: async () => undefined,
        requestKeyframe: async () => void (subscription.keyframes += 1),
        status: async () => {
          if (host.error !== null) throw { code: host.error };
          return { sharer: peer, track, generation: null, parent: null, depth: host.depth,
            path: "direct", parentRttMs: 12, measuredBps: 2_000_000, behind: host.behind,
            totals: { receivedFrames: 0, receivedBytes: 0, skippedFrames: 0, lateFrames: 0,
              reparents: 0, relayedFrames: 0, relayDropped: 0, relaySkips: 0 } };
        },
        reportDecoder: () => undefined,
        stop: () => options.releaseMs === undefined
          ? Promise.resolve(void (subscription.stopped = true))
          : new Promise((resolve) => void deps.setTimeout(() => {
            subscription.stopped = true;
            resolve();
          }, options.releaseMs!)),
      };
      return handle;
    },
    createDecoderHost: () => {
      const host: DecodeHost = {
        create(hooks, decoderOptions) {
          const decoder: FakeDecoder = {
            hooks, options: decoderOptions, configured: [], frames: [], closed: false,
            attachCanvas: () => undefined,
            attachOffscreen: () => undefined,
            configure: (stream) => void decoder.configured.push(stream),
            decode: (frame) => void decoder.frames.push(frame),
            detach: async () => null,
            close: () => void (decoder.closed = true),
          };
          decoders.push(decoder);
          return decoder as unknown as StreamDecoder;
        },
        close: () => undefined,
      };
      hosts.push(host);
      return host;
    },
    createCanvas: () => {
      const canvas = { remove: vi.fn() };
      canvases.push(canvas);
      return canvas as unknown as HTMLCanvasElement;
    },
    isSharerLive: async () => live,
    onCallChange: () => () => undefined,
    callKey: () => "call:1",
    windowVisible: () => visible,
    onWindowVisibility: (listener) => {
      visibilityListener = listener;
      return () => { if (visibilityListener === listener) visibilityListener = null; };
    },
    errorCode: (value) => (value as { code?: string }).code ?? "unknown",
    reportStats: async (line) => void stats.push(line),
    reportTrouble: async (name, code) => void troubles.push(`${name} ${code}`),
    now: () => now,
    random: () => 0.5,
    setTimeout: (callback, ms) => {
      const id = nextTimer++;
      timers.set(id, { at: now + ms, callback });
      return id;
    },
    clearTimeout: (id) => void timers.delete(id),
  };
  const registry = createMediaRegistry(deps);
  return {
    registry, subscriptions, decoders, hosts, canvases, timers, host, stats, troubles,
    advance(ms: number) {
      now += ms;
      for (const [id, timer] of [...timers]) {
        if (timer.at > now) continue;
        timers.delete(id);
        timer.callback();
      }
    },
    failNext(code: string | null) { error = code; },
    setLive(next: boolean) { live = next; },
    setWindowVisible(next: boolean, notify = true) {
      visible = next;
      if (notify) visibilityListener?.();
    },
    now: () => now,
  };
}

async function settle() {
  await new Promise((resolve) => setTimeout(resolve, 0));
  await new Promise((resolve) => setTimeout(resolve, 0));
}

async function start(h: ReturnType<typeof harness>, key: string, ask: MediaAsk = ASK) {
  await h.registry.want(key, ask);
  await settle();
  return h.subscriptions.at(-1)!;
}

describe("the subscription registry", () => {
  it("keeps one entry per (peer, track): stopping one leaves the other running", async () => {
    const h = harness();
    await start(h, CAMERA);
    await start(h, OTHER_CAMERA);
    expect(h.subscriptions).toHaveLength(2);
    expect(h.registry.getState(CAMERA).phase).toBe("watching");
    expect(h.registry.getState(OTHER_CAMERA).phase).toBe("watching");

    await h.registry.want(CAMERA, null);
    expect(h.subscriptions[0]?.stopped).toBe(true);
    expect(h.subscriptions[1]?.stopped).toBe(false);
    expect(h.registry.getState(CAMERA).phase).toBe("idle");
    expect(h.registry.getState(OTHER_CAMERA).phase).toBe("watching");
    expect(h.registry.getState(OTHER_CAMERA).peer).toEqual(KENJI);
  });

  it("subscribes with this device's decoders and its highest H.264 level", async () => {
    const h = harness();
    const subscription = await start(h, CAMERA);
    expect(subscription.decoders).toEqual(["h264_annexb"]);
    expect(subscription.h264Level).toBe(42);
    expect(subscription.ask).toEqual(ASK);
  });

  it("fails one entry without touching the others", async () => {
    const h = harness();
    await start(h, OTHER_CAMERA);
    h.failNext("screen_share_blocked");
    const result = await h.registry.want(CAMERA, ASK);
    await settle();
    expect(result).toEqual({ ok: false, reason: "backend", code: "screen_share_blocked" });
    expect(h.registry.getState(CAMERA).phase).toBe("idle");
    expect(h.registry.getState(OTHER_CAMERA).phase).toBe("watching");
  });

  it("keeps the canvas of a watch across a layout change and makes a new one for a new watch", async () => {
    const h = harness();
    const subscription = await start(h, CAMERA);
    const canvas = h.registry.canvasOf(CAMERA);
    expect(canvas).not.toBeNull();
    const release = h.registry.holdStage(CAMERA);
    release();
    expect(h.registry.canvasOf(CAMERA)).toBe(canvas);
    expect(h.canvases).toHaveLength(1);

    subscription.handlers.onEnded("stream_ended");
    await h.registry.want(CAMERA, null);
    await start(h, CAMERA);
    expect(h.registry.canvasOf(CAMERA)).not.toBe(canvas);
    expect(h.canvases).toHaveLength(2);
  });

  it("pauses the sharer's video after ten hidden seconds, and resumes on the next hold", async () => {
    const h = harness();
    const subscription = await start(h, CAMERA);
    subscription.handlers.onInfo(info());
    const first = h.registry.holdStage(CAMERA);
    h.decoders.at(-1)!.hooks.onSize({ width: 1_280, height: 720 });
    h.advance(10_000);
    expect(subscription.wants).toEqual([]);
    first();
    h.advance(10_000);
    expect(subscription.wants.at(-1)).toEqual({ ...ASK, encoding: null });
    h.registry.holdStage(CAMERA);
    expect(subscription.wants.at(-1)).toEqual(ASK);
  });

  it("resumes a watch when the window became visible without its event", async () => {
    const h = harness();
    const subscription = await start(h, CAMERA);
    subscription.handlers.onInfo(info());
    h.registry.holdStage(CAMERA);
    h.setWindowVisible(false, false);
    h.advance(500);
    await settle();
    h.advance(10_000);
    await settle();
    expect(subscription.wants.at(-1)).toEqual({ ...ASK, encoding: null });
    h.setWindowVisible(true, false);
    h.advance(500);
    expect(subscription.wants.at(-1)).toEqual(ASK);
    expect(h.registry.getState(CAMERA).video).toBe(true);
  });

  it("takes the retry path when a watch draws no picture within ten seconds", async () => {
    const h = harness();
    const subscription = await start(h, CAMERA);
    h.registry.holdStage(CAMERA);
    subscription.handlers.onInfo(info());
    await run(h, 9_900);
    expect(h.registry.getState(CAMERA).phase).toBe("watching");
    h.advance(100);
    await settle();
    expect(h.registry.getState(CAMERA).notice).toBe("reconnecting");
    expect(h.registry.getState(CAMERA).phase).toBe("starting");
    expect(h.troubles).toContain("watch-no-picture camera-timeout");
  });

  it("asks an unreachable sharer again every 750 ms, then gives up", async () => {
    const h = harness({ subscribeError: "screen_share_sharer_unreachable" });
    const result = h.registry.want(CAMERA, ASK);
    await settle();
    expect(h.subscriptions).toHaveLength(0);
    for (let i = 0; i < 3; i += 1) {
      h.advance(750);
      await settle();
    }
    expect(h.subscriptions).toHaveLength(0);
    h.failNext(null);
    h.advance(750);
    await settle();
    await expect(result).resolves.toEqual({ ok: true });
    expect(h.subscriptions).toHaveLength(1);
  });

  it("reopens a new generation even before the old handle ends", async () => {
    const h = harness();
    await h.registry.want(SCREEN, ASK, { generation: "7" });
    await h.registry.want(SCREEN, ASK, { generation: "8" });
    await settle();
    expect(h.subscriptions).toHaveLength(2);
    expect(h.subscriptions[0]?.stopped).toBe(true);
  });

  it("holds a refusal across quality changes until one explicit retry", async () => {
    const h = harness();
    h.failNext("screen_share_blocked");
    await h.registry.want(CAMERA, ASK, { generation: "7" });
    h.advance(8_000);
    await h.registry.want(CAMERA, { ...ASK, maxHeight: 360 }, { generation: "7" });
    expect(h.registry.getState(CAMERA).ended?.reason).toBe("unavailable");
    expect(h.subscriptions).toHaveLength(0);
    h.failNext(null);
    await h.registry.want(CAMERA, ASK, { generation: "7", retry: true });
    await settle();
    expect(h.subscriptions).toHaveLength(1);
  });

  it("keeps a failure until retry, and a stop is no news", async () => {
    const h = harness();
    const subscription = await start(h, CAMERA);
    subscription.handlers.onEnded("unavailable");
    await settle();
    expect(h.registry.getState(CAMERA).ended?.reason).toBe("unavailable");
    h.advance(8_000);
    expect(h.registry.getState(CAMERA).ended?.reason).toBe("unavailable");

    const next = await start(h, CAMERA);
    next.handlers.onEnded("stopped");
    await settle();
    expect(h.registry.getState(CAMERA).ended).toBeNull();
  });

  it("asks a full sharer again after 5 s, then 10 s, saying why it waits until then", async () => {
    const h = harness();
    const subscription = await start(h, CAMERA);
    subscription.handlers.onEnded("full");
    await settle();
    h.advance(4_999);
    await settle();
    expect(h.registry.getState(CAMERA).ended?.reason).toBe("full");
    expect(h.subscriptions).toHaveLength(1);
    h.advance(1);
    await settle();
    expect(h.subscriptions).toHaveLength(2);
    h.subscriptions[1]!.handlers.onEnded("full");
    await settle();
    h.advance(9_999);
    await settle();
    expect(h.registry.getState(CAMERA).ended?.reason).toBe("full");
    h.advance(1);
    await settle();
    expect(h.subscriptions).toHaveLength(3);
  });

  it("ends persistent Full retries and resets the budget for a new watch", async () => {
    const h = harness();
    await start(h, CAMERA);
    for (const delay of [5_000, 10_000, 20_000, 20_000]) {
      h.subscriptions.at(-1)!.handlers.onEnded("full");
      h.advance(delay);
      await settle();
    }
    expect(h.subscriptions).toHaveLength(4);
    expect(h.registry.getState(CAMERA).phase).toBe("idle");
    await h.registry.want(CAMERA, null);
    const next = await start(h, CAMERA);
    next.handlers.onEnded("full");
    h.advance(5_000);
    await settle();
    expect(h.subscriptions).toHaveLength(6);
  });

  it("settles a cancelled wait for an unreachable peer", async () => {
    const h = harness({ subscribeError: "screen_share_sharer_unreachable" });
    let result: unknown;
    void h.registry.want(CAMERA, ASK).then(value => { result = value; });
    await settle();
    await h.registry.want(CAMERA, null);
    await settle();
    expect(result).toEqual({ ok: false, reason: "cancelled" });
  });

  it("requires a new picture to earn another automatic relink", async () => {
    const h = harness();
    const first = await start(h, CAMERA);
    h.decoders.at(-1)!.hooks.onSize({ width: 320, height: 180 });
    first.handlers.onEnded("link_lost");
    await settle();
    h.advance(1_500);
    await settle();
    h.subscriptions[1]!.handlers.onEnded("link_lost");
    await settle();
    h.advance(1_500);
    await settle();
    expect(h.subscriptions).toHaveLength(2);
    expect(h.registry.getState(CAMERA).ended?.reason).toBe("link_lost");
  });

  it("gives a full sharer's second ask a new canvas, never the one the first decoder took", async () => {
    const h = harness();
    const subscription = await start(h, CAMERA);
    const first = h.decoders.at(-1)!.options.canvas;
    const session = h.registry.getState(CAMERA).session;
    subscription.handlers.onEnded("full");
    await settle();
    h.advance(5_000);
    await settle();
    expect(h.subscriptions).toHaveLength(2);
    expect(h.registry.getState(CAMERA).session).toBeGreaterThan(session);
    expect(h.decoders.at(-1)!.options.canvas).not.toBe(first);
    expect(h.canvases).toHaveLength(2);
    expect(h.canvases[0]!.remove).toHaveBeenCalled();
  });

  it("gives a lost link's second watch a new canvas too", async () => {
    const h = harness();
    const subscription = await start(h, CAMERA);
    const first = h.decoders.at(-1)!.options.canvas;
    subscription.handlers.onInfo(info());
    subscription.handlers.onEnded("link_lost");
    await settle();
    h.advance(750);
    await settle();
    expect(h.subscriptions).toHaveLength(2);
    expect(h.decoders.at(-1)!.options.canvas).not.toBe(first);
  });

  it("makes a lost link again on its own after a random moment, if the sharer is live", async () => {
    const h = harness();
    const subscription = await start(h, CAMERA);
    subscription.handlers.onInfo(info());
    subscription.handlers.onEnded("link_lost");
    await settle();
    expect(h.subscriptions).toHaveLength(1);
    h.advance(750);
    await settle();
    expect(h.subscriptions).toHaveLength(2);
  });

  it("does not chase a second lost link before a picture was drawn", async () => {
    const h = harness();
    const subscription = await start(h, CAMERA);
    subscription.handlers.onEnded("link_lost");
    await settle();
    h.advance(750);
    await settle();
    h.subscriptions[1]!.handlers.onEnded("link_lost");
    await settle();
    h.advance(1_500);
    await settle();
    expect(h.subscriptions).toHaveLength(2);
    expect(h.registry.getState(CAMERA).ended?.reason).toBe("link_lost");
  });

  it("watches a screen that restarted within the minute again, spread by the jitter", async () => {
    const h = harness();
    const subscription = await start(h, SCREEN);
    subscription.handlers.onEnded("stream_ended");
    await settle();
    await h.registry.want(SCREEN, ASK);
    await settle();
    expect(h.subscriptions).toHaveLength(1);
    h.advance(750);
    await settle();
    expect(h.subscriptions).toHaveLength(2);
  });

  it("reports the stream info, a drawn picture and the ending on that entry", async () => {
    const h = harness();
    const subscription = await start(h, CAMERA);
    const decoder = h.decoders.at(-1)!;
    subscription.handlers.onInfo(info("9"));
    expect(h.registry.getState(CAMERA).info?.generation).toBe("9");
    expect(decoder.configured.at(-1)?.generation).toBe("9");
    decoder.hooks.onSize({ width: 1_280, height: 720 });
    expect(h.registry.getState(CAMERA).playing).toBe(true);
    expect(h.registry.getState(CAMERA).size).toEqual({ width: 1_280, height: 720 });
    expect(h.registry.getState(CAMERA).phase).toBe("watching");
  });

  it("counts its changes for useSyncExternalStore and lists its states", async () => {
    const h = harness();
    const before = h.registry.version();
    const listener = vi.fn();
    const stop = h.registry.subscribe(listener);
    await start(h, CAMERA);
    expect(h.registry.version()).toBeGreaterThan(before);
    expect(listener).toHaveBeenCalled();
    expect(h.registry.states().some((state) => state.key === CAMERA)).toBe(true);
    stop();
  });

  it("hosts every low camera picture in one worker and main or screen each in its own", async () => {
    const h = harness();
    await start(h, CAMERA, { encoding: 1, maxTemporal: 0, maxHeight: 0 });
    await start(h, OTHER_CAMERA, { encoding: 1, maxTemporal: 0, maxHeight: 0 });
    expect(h.hosts).toHaveLength(1);
    expect(h.decoders).toHaveLength(2);
    await start(h, SCREEN, ASK);
    expect(h.hosts).toHaveLength(2);
    await h.registry.stopAll();
    expect(h.decoders.every((decoder) => decoder.closed)).toBe(true);
  });

  it("moves a camera picture when the viewer asks for another encoding too", async () => {
    const h = harness();
    await start(h, CAMERA, { encoding: 1, maxTemporal: 0, maxHeight: 0 });
    expect(h.decoders.at(-1)?.options.encoding).toBe(1);
    const subscription = h.subscriptions.at(-1)!;
    subscription.handlers.onInfo(info());
    await h.registry.want(CAMERA, ASK);
    expect(h.decoders.at(-1)?.options.encoding).toBe(0);
    expect(h.decoders.at(-1)?.options.software).toBe(false);
    await h.registry.want(CAMERA, { encoding: 1, maxTemporal: 0, maxHeight: 0 });
    expect(h.decoders.at(-1)?.options.encoding).toBe(1);
    expect(h.decoders.at(-1)?.options.software).toBe(true);
  });

  it("moves a camera picture to the encoding the publisher serves", async () => {
    const h = harness();
    const subscription = await start(h, CAMERA);
    subscription.handlers.onInfo(info());
    expect(h.decoders.at(-1)?.options.encoding).toBe(0);
    const shown = h.registry.canvasOf(CAMERA);
    subscription.handlers.onServing?.({ generation: "7", encoding: 1, reason: 1 });
    await settle();
    expect(h.registry.getState(CAMERA).video).toBe(true);
    expect(h.decoders.at(-1)?.options.encoding).toBe(1);
    expect(h.decoders.at(-1)?.options.software).toBe(true);
    // The platform refused the hand-back: a fresh canvas waits for the first drawn frame.
    const fresh = h.decoders.at(-1)?.options.canvas;
    expect(fresh).not.toBe(shown);
    expect(h.registry.canvasOf(CAMERA)).toBe(shown);
    h.decoders.at(-1)?.hooks.onSize({ width: 320, height: 180 });
    expect(h.registry.canvasOf(CAMERA)).toBe(fresh);
    subscription.handlers.onServing?.({ generation: "7", encoding: 0, reason: 1 });
    await settle();
    expect(h.decoders.at(-1)?.options.encoding).toBe(0);
    expect(h.decoders.at(-1)?.options.software).toBe(false);
  });
});

/** One frame of a watched screen, in order after `sequence - 1`. */
function screenFrame(sequence: number, keyframe = false): ViewerFrame {
  return { keyframe, codec: "h264_annexb", track: "screen", encoding: 0, temporal: 0,
    generation: 7n, sequence, timestampUs: sequence * 33_333, captureUnixUs: 0,
    message: new ArrayBuffer(8), payloadOffset: 0 };
}

/** The timestamp `screenFrame(sequence)` carries. */
const timeOf = (sequence: number) => sequence * 33_333;

/** A shown screen whose first picture was drawn. */
async function watching(h: ReturnType<typeof harness>) {
  h.registry.holdStage(SCREEN);
  const subscription = await start(h, SCREEN);
  subscription.handlers.onInfo(info());
  subscription.handlers.onFrame(screenFrame(0, true));
  h.decoders.at(-1)!.hooks.onSize({ width: 1_280, height: 720 });
  h.decoders.at(-1)!.hooks.onQueue(0, 1, timeOf(0));
  return subscription;
}

/** `ms` of the clock in steps of 100 ms, `each` before every step. */
async function run(h: ReturnType<typeof harness>, ms: number, each?: (at: number) => void) {
  for (let at = 0; at < ms; at += 100) {
    each?.(at);
    h.advance(100);
    await settle();
  }
}

const keyframesAsked = (h: ReturnType<typeof harness>) =>
  h.subscriptions.reduce((sum, subscription) => sum + subscription.keyframes, 0);

describe("a picture that stands still", () => {
  it("is asked a keyframe for when frames come and none is drawn", async () => {
    const h = harness();
    const subscription = await watching(h);
    let sequence = 1;
    await run(h, 2_000, () => subscription.handlers.onFrame(screenFrame(sequence++)));
    expect(subscription.keyframes).toBe(1);
    expect(h.registry.getState(SCREEN).catchingUp).toBe(true);
    expect(h.troubles).toEqual(["watch-frozen screen-undrawn"]);

    // The keyframe draws: the freeze is over, and nothing more is asked.
    subscription.handlers.onFrame(screenFrame(sequence++, true));
    h.decoders.at(-1)!.hooks.onQueue(0, 2, timeOf(sequence - 1));
    expect(h.troubles.at(-1)).toMatch(/^watch-moving screen-2000ms$/u);
    let drawn = 2;
    await run(h, 5_000, () => {
      subscription.handlers.onFrame(screenFrame(sequence++));
      h.decoders.at(-1)!.hooks.onQueue(0, ++drawn, timeOf(sequence - 1));
    });
    expect(subscription.keyframes).toBe(1);
    expect(h.subscriptions).toHaveLength(1);
  });

  it("is asked a keyframe for when the sharer goes on and nothing comes", async () => {
    const h = harness();
    const subscription = await watching(h);
    h.host.behind = true;
    await run(h, 2_500);
    expect(subscription.keyframes).toBe(1);
    expect(h.troubles).toEqual(["watch-frozen screen-silent"]);
    expect(h.subscriptions).toHaveLength(1);
  });

  it("is made again by itself when keyframes do not help, as showing the window again was", async () => {
    const h = harness();
    const subscription = await watching(h);
    const canvas = h.registry.canvasOf(SCREEN);
    h.host.behind = true;
    await run(h, 7_000);
    expect(subscription.keyframes).toBe(2);
    expect(subscription.stopped).toBe(true);
    expect(h.subscriptions).toHaveLength(2);
    expect(h.registry.canvasOf(SCREEN)).not.toBe(canvas);
    expect(h.troubles).toContain("watch-rewatch screen-1");

    // The new watch plays, and is left alone.
    h.host.behind = false;
    const next = h.subscriptions[1]!;
    next.handlers.onInfo(info());
    next.handlers.onFrame(screenFrame(90, true));
    h.decoders.at(-1)!.hooks.onSize({ width: 1_280, height: 720 });
    h.decoders.at(-1)!.hooks.onQueue(0, 1, timeOf(90));
    expect(h.registry.getState(SCREEN).notice).toBeNull();
    await run(h, 10_000);
    expect(h.subscriptions).toHaveLength(2);
    expect(next.keyframes).toBe(0);
  });

  it("is made again at once when the keyframe came and still drew nothing", async () => {
    const h = harness();
    const subscription = await watching(h);
    let sequence = 1;
    await run(h, 3_500, (at) =>
      subscription.handlers.onFrame(screenFrame(sequence++, at === 2_200)));
    expect(subscription.keyframes).toBe(1);
    expect(h.subscriptions).toHaveLength(2);
  });

  it("is made again when the host knows no such watch any more", async () => {
    const h = harness();
    await watching(h);
    h.host.error = "screen_share_not_watching";
    await run(h, 3_000);
    expect(h.troubles).toContain("watch-frozen screen-gone");
    expect(h.subscriptions).toHaveLength(2);
  });

  it("is chased within bounds, however long it lasts", async () => {
    const h = harness();
    await watching(h);
    h.host.behind = true;
    await run(h, 60_000);
    expect(h.subscriptions.length).toBeLessThanOrEqual(3);
    expect(keyframesAsked(h)).toBeLessThanOrEqual(12);
  }, 20_000);

  it("is left to the host while it places or repairs the watch", async () => {
    const h = harness();
    await watching(h);
    h.host.behind = true;
    h.host.depth = null;
    await run(h, 15_000);
    expect(h.subscriptions).toHaveLength(1);
  });

  it("is no freeze on a still screen, nor on a stage nobody sees", async () => {
    const still = harness();
    const subscription = await watching(still);
    await run(still, 30_000);
    expect(subscription.keyframes).toBe(0);
    expect(still.subscriptions).toHaveLength(1);
    expect(still.troubles).toEqual([]);

    const hidden = harness();
    const unseen = await start(hidden, SCREEN);
    unseen.handlers.onInfo(info());
    hidden.host.behind = true;
    await run(hidden, 8_000);
    expect(unseen.keyframes).toBe(0);
    expect(hidden.troubles).toEqual([]);
  });

  it("is told from the picture before it, on a screen that then stands still", async () => {
    const h = harness();
    const subscription = await watching(h);
    // Frame 2 comes after frame 1 drew and before the report that says so, and never draws.
    subscription.handlers.onFrame(screenFrame(1));
    await run(h, 400);
    subscription.handlers.onFrame(screenFrame(2));
    await run(h, 100);
    h.decoders.at(-1)!.hooks.onQueue(0, 2, timeOf(1));
    await run(h, 2_500);
    expect(subscription.keyframes).toBe(1);
    expect(h.troubles).toEqual(["watch-frozen screen-undrawn"]);
  });

  it("costs one keyframe, not a chase, where a decoder holds its newest frame back", async () => {
    const h = harness();
    const subscription = await watching(h);
    let newest = 0;
    let drawn = 1;
    /** A frame comes, and only now does the one before it show. */
    const push = (keyframe: boolean) => {
      subscription.handlers.onFrame(screenFrame(++newest, keyframe));
      h.decoders.at(-1)!.hooks.onQueue(0, ++drawn, timeOf(newest - 1));
    };
    push(false);
    push(false);
    let answered = 0;
    await run(h, 60_000, () => {
      if (subscription.keyframes > answered) { answered = subscription.keyframes; push(true); }
    });
    expect(subscription.keyframes).toBe(1);
    expect(h.subscriptions).toHaveLength(1);
  }, 20_000);

  it("is made again only once the host let the last watch go", async () => {
    const h = harness({ releaseMs: 700 });
    await watching(h);
    h.host.behind = true;
    await run(h, 7_500);
    expect(h.subscriptions).toHaveLength(2);
    expect(h.subscriptions[0]?.stopped).toBe(true);
    expect(h.registry.getState(SCREEN).phase).toBe("watching");
    expect(h.registry.getState(SCREEN).ended).toBeNull();
  });

  it("is made again although the host is slower than the wait for it", async () => {
    const h = harness({ releaseMs: 3_000 });
    await watching(h);
    h.host.behind = true;
    await run(h, 10_000);
    expect(h.subscriptions).toHaveLength(2);
    expect(h.registry.getState(SCREEN).phase).toBe("watching");
  });

  it("is left stopped when the person stops while the last watch is let go", async () => {
    const h = harness({ releaseMs: 1_500 });
    await watching(h);
    h.host.behind = true;
    await run(h, 6_500);
    await h.registry.want(SCREEN, null);
    await run(h, 5_000);
    expect(h.subscriptions).toHaveLength(1);
    expect(h.registry.getState(SCREEN).phase).toBe("idle");
  });

  it("stops saying it catches up once it moved, with no further frame to say so", async () => {
    const h = harness();
    const subscription = await watching(h);
    h.host.behind = true;
    await run(h, 2_100);
    expect(h.registry.getState(SCREEN).catchingUp).toBe(true);
    h.host.behind = false;
    await run(h, 200);
    subscription.handlers.onFrame(screenFrame(1, true));
    await run(h, 200);
    h.decoders.at(-1)!.hooks.onQueue(0, 2, timeOf(1));
    // Shown for its least time, then gone, and the screen never moves again.
    expect(h.registry.getState(SCREEN).catchingUp).toBe(true);
    await run(h, 1_500);
    expect(h.registry.getState(SCREEN).catchingUp).toBe(false);
  });

  it("keeps a notice that came again while the last one was about to go", async () => {
    const h = harness();
    const subscription = await watching(h);
    subscription.handlers.onNotice("catching_up");
    await run(h, 500);
    subscription.handlers.onFrame(screenFrame(1, true));
    await run(h, 500);
    subscription.handlers.onNotice("catching_up");
    await run(h, 800);
    expect(h.registry.getState(SCREEN).catchingUp).toBe(true);
  });

  it("is not chased after the sharer stopped", async () => {
    const h = harness({ live: false });
    await watching(h);
    h.host.behind = true;
    await run(h, 8_000);
    expect(h.subscriptions).toHaveLength(1);
    expect(h.registry.getState(SCREEN).ended?.reason).toBe("link_lost");
  });
});

describe("the stats of a watch", () => {
  it("count its freezes, keyframes and their wait, decoder trouble and unreadable batches", async () => {
    const h = harness();
    const subscription = await watching(h);
    const { hooks } = h.decoders.at(-1)!;
    let sequence = 1;
    let drawn = 1;
    const frame = (keyframe = false) => subscription.handlers.onFrame(
      screenFrame(sequence++, keyframe));
    hooks.onTrouble?.({ errors: 1, dropped: 0 });
    hooks.onKeyframeNeeded();
    await run(h, 600);
    frame(true);
    hooks.onQueue(0, ++drawn, timeOf(sequence - 1));
    hooks.onTrouble?.({ errors: 0, dropped: 4 });
    subscription.handlers.onUnreadable?.();
    await run(h, 300);
    frame(true);
    hooks.onQueue(0, ++drawn, timeOf(sequence - 1));
    // A freeze of two seconds or so, ended by the watchdog's keyframe.
    await run(h, 2_000, () => frame());
    frame(true);
    hooks.onQueue(0, ++drawn, timeOf(sequence - 1));
    await run(h, 7_200, (at) => {
      if (at % 1_000 === 0) { frame(); hooks.onQueue(0, ++drawn, timeOf(sequence - 1)); }
    });
    expect(h.stats).toHaveLength(1);
    expect(h.stats[0]).toMatchObject({
      track: "screen", path: "direct", askedWidth: 1_280, askedHeight: 720,
      frozenCount: 1, keyframesAsked: 3, keyframesAnswered: 3, keyframeWaitMs: 600,
      decoderErrors: 1, droppedDecode: 4, droppedBatches: 1, rewatches: 0,
    });
    expect(h.stats[0]!.frozenMs).toBeGreaterThanOrEqual(1_500);
    expect(h.stats[0]!.frozenMs).toBeLessThanOrEqual(2_500);
    // The next window counts only its own pictures, not all since the watch began.
    await run(h, 10_000, (at) => {
      if (at % 500 === 0) { frame(); hooks.onQueue(0, ++drawn, timeOf(sequence - 1)); }
    });
    expect(h.stats).toHaveLength(2);
    expect(h.stats[1]!.decodedFps).toBeCloseTo(2, 0);
    expect(h.stats[1]).toMatchObject({ frozenCount: 0, frozenMs: 0, keyframesAsked: 0 });
  });

  it("say what a watch counted when it ends inside a window", async () => {
    const h = harness();
    await watching(h);
    h.host.behind = true;
    await run(h, 7_000);
    expect(h.subscriptions).toHaveLength(2);
    expect(h.stats[0]).toMatchObject({ frozenCount: 1, keyframesAsked: 2, rewatches: 1 });
  });

  it("say that a watch was made again, even right after a ten second line", async () => {
    const h = harness();
    const subscription = await watching(h);
    // The picture stops at 5.5 s: keyframes at 7 s and 9 s, the line at 10 s, the new watch at 11 s.
    await run(h, 5_500);
    subscription.handlers.onFrame(screenFrame(1));
    await run(h, 7_000);
    expect(h.subscriptions).toHaveLength(2);
    expect(h.stats).toHaveLength(2);
    expect(h.stats[0]).toMatchObject({ frozenCount: 1, keyframesAsked: 2, rewatches: 0 });
    expect(h.stats[1]).toMatchObject({ keyframesAsked: 0, rewatches: 1 });
    const frozenMs = h.stats[0]!.frozenMs + h.stats[1]!.frozenMs;
    expect(frozenMs).toBeGreaterThan(4_500);
  });
});
