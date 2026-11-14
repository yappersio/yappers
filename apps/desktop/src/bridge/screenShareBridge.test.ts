import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { encodeFrameMessage, type FrameHeader } from "./screenShareFrame";
import {
  ACK_EVERY_FRAMES,
  armScreenCapture,
  disarmScreenCapture,
  getScreenShareSettings,
  getScreenShareState,
  getScreenShareStreamers,
  listenForScreenShareChanges,
  openScreenRecordingSettings,
  parseSharerEvent,
  parseViewerEvent,
  prepareCameraWatches,
  SCREEN_SHARE_CHANGED_EVENT,
  SCREEN_SHARE_ERROR_CODES,
  setScreenShareHelpRelay,
  setScreenShareStreamVolume,
  shareSettingsArgument,
  startNativeScreenShare,
  startScreenShare,
  stopOrphanedScreenShares,
  watchScreenShare,
  type ScreenShareCodec,
  type ShareHandle,
  type ShareSettings,
  type SharerHandlers,
  type StreamPeer,
  type ViewerFrame,
  type WatchHandle,
  type WatchHandlers,
} from "./screenShareBridge";

vi.mock("@tauri-apps/api/core", () => {
  class FakeChannel {
    static instances: FakeChannel[] = [];
    id: number;
    onmessage: (message: unknown) => void = () => undefined;
    constructor() {
      this.id = 70 + FakeChannel.instances.length;
      FakeChannel.instances.push(this);
    }
  }
  return { invoke: vi.fn(), Channel: FakeChannel };
});

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

/** The channel the bridge opened last, and a way to push a message through it. */
function lastChannel(): { id: number; send(message: unknown): void } {
  const instances = (
    Channel as unknown as { instances: Array<{ id: number; onmessage: (m: unknown) => void }> }
  ).instances;
  const channel = instances.at(-1);
  if (channel === undefined) throw new Error("no channel was opened");
  return { id: channel.id, send: (message) => channel.onmessage(message) };
}

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const SHARER: StreamPeer = { accountId: "a".repeat(64), deviceId: "b".repeat(64) };
const VIEWER: StreamPeer = { accountId: "c".repeat(64), deviceId: "d".repeat(64) };
const GENERATION = "18446744073709551615";
const ENCODER = { codecString: "avc1.640028", hardware: true, temporalLayers: false };

const settings: ShareSettings = {
  quality: { resolution: "p1080", frameRate: 30 },
  stream: { codec: "h264_annexb", width: 1_920, height: 1_080, fps: 30, audio: false, source: "screen" },
};

const streamInfo = {
  generation: GENERATION,
  codec: "h264_annexb",
  width: 1_920,
  height: 1_080,
  fps: 30,
  audio: false,
  source: "screen",
};

function presetsFixture() {
  return SHARE_RESOLUTIONS_FIXTURE.flatMap((resolution, index) =>
    [15, 30, 60].map((frameRate) => ({
      resolution,
      frameRate,
      maxWidth: [1_280, 1_920, 2_560, 2_560][index],
      maxHeight: [720, 1_080, 1_440, 1_440][index],
      targetBps: 2_500_000,
      directViewers: 3,
    })),
  );
}

const SHARE_RESOLUTIONS_FIXTURE = ["p720", "p1080", "p1440", "source"];

const settingsResponse = {
  helpRelay: true,
  privacyMode: false,
  uploadEstimateBps: 10_000_000,
  capture: "webview",
  streamAudio: true,
  streamVolume: { gainPercent: 100, muted: false },
  presets: presetsFixture(),
  camera: false,
};

const liveShare = {
  generation: GENERATION,
  quality: { resolution: "p1080", frameRate: 30 },
  stream: { codec: "h264_annexb", width: 1_920, height: 1_080, fps: 30, audio: false, source: "screen" },
  viewers: [
    { peer: VIEWER, parent: null, depth: 1 },
    { peer: SHARER, parent: VIEWER, depth: 2 },
  ],
};

const stateResponse = {
  live: liveShare,
  watching: SHARER,
  streams: [{ sharer: SHARER, info: streamInfo }],
};

const idleState = { live: null, watching: null, streams: [] };

function sharerHandlers(): SharerHandlers {
  return {
    onTargets: vi.fn(),
    onKeyframeWanted: vi.fn(),
    onNotice: vi.fn(),
    onViewers: vi.fn(),
    onEnded: vi.fn(),
  };
}

function watchHandlers(): WatchHandlers {
  return { onInfo: vi.fn(), onFrame: vi.fn(), onNotice: vi.fn(), onEnded: vi.fn() };
}

const HEADER: FrameHeader = {
  keyframe: true,
  codec: "h264_annexb",
  generation: 2n ** 64n - 1n,
  sequence: 1,
  timestampUs: 33_000,
};

function frameMessage(sequence: number, keyframe = false): ArrayBuffer {
  return encodeFrameMessage({ ...HEADER, sequence, keyframe }, new Uint8Array([sequence]));
}

/** Standard base64 of a frame message, as the Android request carries it. */
function base64Of(buffer: ArrayBuffer): string {
  let binary = "";
  for (const byte of new Uint8Array(buffer)) binary += String.fromCharCode(byte);
  return btoa(binary);
}

/** Lets the microtasks and the timers that are due run: what the bridge defers happens. */
async function tick() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
  (Channel as unknown as { instances: unknown[] }).instances.length = 0;
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("settings and state", () => {
  it("reads the settings, presets included", async () => {
    vi.mocked(invoke).mockResolvedValue(settingsResponse);
    await expect(getScreenShareSettings()).resolves.toEqual(settingsResponse);
    expect(invoke).toHaveBeenCalledWith("screen_share_settings");
  });

  it.each([
    ["extra key", { ...settingsResponse, extra: 1 }],
    ["non-boolean help relay", { ...settingsResponse, helpRelay: "yes" }],
    ["negative upload", { ...settingsResponse, uploadEstimateBps: -1 }],
    ["presets not a list", { ...settingsResponse, presets: {} }],
    [
      "unknown preset resolution",
      { ...settingsResponse, presets: [{ ...presetsFixture()[0], resolution: "p4k" }] },
    ],
    [
      "frame rate outside the presets",
      { ...settingsResponse, presets: [{ ...presetsFixture()[0], frameRate: 24 }] },
    ],
    [
      "zero preset width",
      { ...settingsResponse, presets: [{ ...presetsFixture()[0], maxWidth: 0 }] },
    ],
    ["no word on sound", { ...settingsResponse, streamAudio: undefined }],
    ["an unknown kind of capture", { ...settingsResponse, capture: "magic" }],
    ["the old capture flag", { ...settingsResponse, capture: undefined, webviewCapture: true }],
    ["a stream volume past 200", {
      ...settingsResponse,
      streamVolume: { gainPercent: 201, muted: false },
    }],
    ["a stream volume with an extra key", {
      ...settingsResponse,
      streamVolume: { gainPercent: 100, muted: false, extra: 1 },
    }],
  ])("rejects settings with: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(getScreenShareSettings()).rejects.toThrow();
  });

  it("saves Help relay calls and streams and returns the settings", async () => {
    const off = { ...settingsResponse, helpRelay: false };
    vi.mocked(invoke).mockResolvedValue(off);
    await expect(setScreenShareHelpRelay(false)).resolves.toEqual(off);
    expect(invoke).toHaveBeenCalledWith("screen_share_set_help_relay", { enabled: false });
    await expect(setScreenShareHelpRelay("no" as unknown as boolean)).rejects.toThrow(
      "enabled is invalid",
    );
  });

  it("keeps the stream volume and returns the settings", async () => {
    const quieter = { ...settingsResponse, streamVolume: { gainPercent: 40, muted: true } };
    vi.mocked(invoke).mockResolvedValue(quieter);
    await expect(setScreenShareStreamVolume({ gainPercent: 40, muted: true })).resolves.toEqual(
      quieter,
    );
    expect(invoke).toHaveBeenCalledWith("screen_share_set_stream_volume", {
      gainPercent: 40,
      muted: true,
    });
    vi.mocked(invoke).mockClear();
    for (const bad of [
      { gainPercent: 201, muted: false },
      { gainPercent: -1, muted: false },
      { gainPercent: 1.5, muted: false },
      { gainPercent: 100, muted: "no" as unknown as boolean },
    ]) {
      await expect(setScreenShareStreamVolume(bad)).rejects.toThrow();
    }
    expect(invoke).not.toHaveBeenCalled();
  });

  it("reads the state of the call", async () => {
    vi.mocked(invoke).mockResolvedValue(stateResponse);
    await expect(getScreenShareState()).resolves.toEqual(stateResponse);
    expect(invoke).toHaveBeenCalledWith("screen_share_state");
    vi.mocked(invoke).mockResolvedValue(idleState);
    await expect(getScreenShareState()).resolves.toEqual(idleState);
  });

  it.each([
    ["extra key", { ...stateResponse, extra: 1 }],
    ["a generation that is not decimal text", {
      ...stateResponse,
      live: { ...liveShare, generation: "0x10" },
    }],
    ["a generation of zero", { ...stateResponse, live: { ...liveShare, generation: "0" } }],
    [
      "a generation past u64",
      { ...stateResponse, live: { ...liveShare, generation: "18446744073709551616" } },
    ],
    ["a generation as a number", { ...stateResponse, live: { ...liveShare, generation: 5 } }],
    [
      "a viewer at depth zero",
      {
        ...stateResponse,
        live: { ...liveShare, viewers: [{ peer: VIEWER, parent: null, depth: 0 }] },
      },
    ],
    [
      "a viewer with a short peer id",
      {
        ...stateResponse,
        live: {
          ...liveShare,
          viewers: [{ peer: { ...VIEWER, accountId: "x" }, parent: null, depth: 1 }],
        },
      },
    ],
    [
      "an announced stream of another codec",
      { ...stateResponse, streams: [{ sharer: SHARER, info: { ...streamInfo, codec: "av1" } }] },
    ],
    [
      "an announced stream of zero size",
      { ...stateResponse, streams: [{ sharer: SHARER, info: { ...streamInfo, width: 0 } }] },
    ],
    [
      "an announced stream of 90 frames a second",
      { ...stateResponse, streams: [{ sharer: SHARER, info: { ...streamInfo, fps: 90 } }] },
    ],
    ["a live share with an unknown quality", {
      ...stateResponse,
      live: { ...liveShare, quality: { resolution: "p1080", frameRate: 24 } },
    }],
    ["watching a malformed peer", { ...stateResponse, watching: { accountId: "a" } }],
  ])("rejects a state with: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(getScreenShareState()).rejects.toThrow();
  });

  it("stops the share and the watch Rust holds for a page that was reloaded", async () => {
    vi.mocked(invoke).mockImplementation(async (command) =>
      command === "screen_share_state" ? stateResponse : null,
    );
    await stopOrphanedScreenShares();
    expect(vi.mocked(invoke).mock.calls.map(([command]) => command)).toEqual([
      "screen_share_state",
      "screen_share_stop",
      "screen_share_stop_watches",
    ]);
  });

  it("resets orphaned watches with empty legacy state and ignores already-gone state", async () => {
    vi.mocked(invoke).mockResolvedValue(idleState);
    await stopOrphanedScreenShares();
    expect(vi.mocked(invoke).mock.calls.map(([command]) => command)).toEqual([
      "screen_share_state", "screen_share_stop_watches",
    ]);

    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "screen_share_state") return { ...idleState, watching: SHARER };
      throw { code: "screen_share_not_watching" };
    });
    await expect(stopOrphanedScreenShares()).resolves.toBeUndefined();
    expect(vi.mocked(invoke).mock.calls.map(([command]) => command)).toEqual([
      "screen_share_state",
      "screen_share_stop_watches",
    ]);

    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "screen_share_state") return { ...idleState, watching: SHARER };
      throw { code: "backend_unavailable" };
    });
    await expect(stopOrphanedScreenShares()).rejects.toEqual({ code: "backend_unavailable" });
  });

  it("asks who streams in a channel by its ids", async () => {
    vi.mocked(invoke).mockResolvedValue({ streamers: [SHARER, VIEWER] });
    await expect(getScreenShareStreamers(SPACE_ID, CHANNEL_ID)).resolves.toEqual([SHARER, VIEWER]);
    expect(invoke).toHaveBeenCalledWith("screen_share_streamers", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
    });
    vi.mocked(invoke).mockResolvedValue({ streamers: [{ accountId: "a" }] });
    await expect(getScreenShareStreamers(SPACE_ID, CHANNEL_ID)).rejects.toThrow();

    vi.mocked(invoke).mockClear();
    await expect(getScreenShareStreamers("short", CHANNEL_ID)).rejects.toThrow(
      "spaceId is invalid",
    );
    await expect(getScreenShareStreamers(SPACE_ID, "short")).rejects.toThrow(
      "channelId is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });

  it("arms and disarms the capture", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await armScreenCapture();
    expect(invoke).toHaveBeenLastCalledWith("screen_share_arm_capture");
    await disarmScreenCapture();
    expect(invoke).toHaveBeenLastCalledWith("screen_share_disarm_capture");
  });

  it("names the codes of the refusals", () => {
    expect(SCREEN_SHARE_ERROR_CODES).toContain("screen_share_not_in_call");
    expect(new Set(SCREEN_SHARE_ERROR_CODES).size).toBe(SCREEN_SHARE_ERROR_CODES.length);
  });
});

describe("the state event", () => {
  it("hands on the state at every well-formed change and drops a malformed one", async () => {
    vi.mocked(listen).mockResolvedValue(vi.fn());
    const onChanged = vi.fn();
    await listenForScreenShareChanges(onChanged);
    const call = vi
      .mocked(listen)
      .mock.calls.find(([event]) => event === SCREEN_SHARE_CHANGED_EVENT);
    if (call === undefined) throw new Error("no listener for the event");
    const handler = call[1] as unknown as (event: { payload: unknown }) => void;

    handler({ payload: stateResponse });
    handler({ payload: { ...stateResponse, live: { ...liveShare, generation: "x" } } });
    handler({ payload: idleState });
    expect(onChanged.mock.calls).toEqual([[stateResponse], [idleState]]);
  });
});

describe("the events of a share", () => {
  it("reads each kind", () => {
    expect(
      parseSharerEvent({ type: "targets", bitrateBps: 2_500_000, fps: 30, resolution: "p1080" }),
    ).toEqual({ type: "targets", bitrateBps: 2_500_000, fps: 30, resolution: "p1080" });
    expect(parseSharerEvent({ type: "keyframe_wanted" })).toEqual({ type: "keyframe_wanted" });
    expect(parseSharerEvent({ type: "notice", notice: "relay_budget" })).toEqual({
      type: "notice",
      notice: "relay_budget",
    });
    expect(parseSharerEvent({ type: "viewers", viewers: [VIEWER] })).toEqual({
      type: "viewers",
      viewers: [VIEWER],
    });
    for (const reason of ["stopped", "listen_standing", "call_left", "app_locked"]) {
      expect(parseSharerEvent({ type: "ended", reason })).toEqual({ type: "ended", reason });
    }
    for (const reason of ["stopped", "source_closed", "failed"]) {
      expect(parseSharerEvent({ type: "capture_ended", reason })).toEqual({
        type: "capture_ended",
        reason,
      });
    }
    expect(parseSharerEvent({ type: "sound_blocked" })).toEqual({ type: "sound_blocked" });
  });

  it.each([
    ["not an object", "targets"],
    ["an unknown type", { type: "exploded" }],
    ["targets with a missing key", { type: "targets", bitrateBps: 1, fps: 30 }],
    [
      "targets with an extra key",
      { type: "targets", bitrateBps: 1, fps: 30, resolution: "p720", x: 1 },
    ],
    ["targets of an unknown size", { type: "targets", bitrateBps: 1, fps: 30, resolution: "p9" }],
    [
      "targets at 0 frames a second",
      { type: "targets", bitrateBps: 1, fps: 0, resolution: "p720" },
    ],
    ["a keyframe request with a key", { type: "keyframe_wanted", x: 1 }],
    ["an unknown notice", { type: "notice", notice: "boredom" }],
    ["viewers not a list", { type: "viewers", viewers: {} }],
    ["a viewer that is no peer", { type: "viewers", viewers: [{ accountId: "a" }] }],
    ["an unknown end", { type: "ended", reason: "eaten" }],
    ["an unknown capture end", { type: "capture_ended", reason: "eaten" }],
    ["a capture end with a key", { type: "capture_ended", reason: "failed", x: 1 }],
    ["a blocked sound with a key", { type: "sound_blocked", x: 1 }],
  ])("takes %s for nothing", (_label, message) => {
    expect(parseSharerEvent(message)).toBeNull();
  });
});

describe("going live", () => {
  it("passes the settings and a channel, and returns the handle", async () => {
    vi.mocked(invoke).mockResolvedValue({ generation: GENERATION });
    const handle = await startScreenShare(settings, sharerHandlers(), ENCODER);
    expect(handle.generation).toBe(GENERATION);
    expect(invoke).toHaveBeenCalledWith("screen_share_start", {
      settings,
      events: expect.objectContaining({ id: lastChannel().id }),
      encoder: ENCODER,
    });
  });

  it("refuses settings outside the presets before it invokes", async () => {
    for (const bad of [
      { ...settings, quality: { resolution: "p1080", frameRate: 24 } },
      { ...settings, quality: { resolution: "p9", frameRate: 30 } },
      { ...settings, stream: { ...settings.stream, codec: "av1" } },
      { ...settings, stream: { ...settings.stream, width: 0 } },
      { ...settings, stream: { ...settings.stream, height: 5_000 } },
      { ...settings, stream: { ...settings.stream, fps: 61 } },
      { ...settings, stream: { ...settings.stream, audio: "yes" } },
      { ...settings, stream: { ...settings.stream, extra: 1 } },
    ]) {
      await expect(
        startScreenShare(bad as unknown as ShareSettings, sharerHandlers(), ENCODER),
      ).rejects.toThrow();
    }
    expect(invoke).not.toHaveBeenCalled();
    expect(shareSettingsArgument(settings)).toEqual(settings);
  });

  it("holds early events until the caller has the handle, then hands them on", async () => {
    const handlers = sharerHandlers();
    let handle: ShareHandle | undefined;
    const heldBy: Array<ShareHandle | undefined> = [];
    vi.mocked(handlers.onTargets).mockImplementation(() => void heldBy.push(handle));
    vi.mocked(handlers.onKeyframeWanted).mockImplementation(() => void heldBy.push(handle));
    let answer: (value: unknown) => void = () => undefined;
    vi.mocked(invoke).mockReturnValue(new Promise((resolve) => (answer = resolve)));
    const started = startScreenShare(settings, handlers, ENCODER);
    lastChannel().send({ type: "targets", bitrateBps: 2_500_000, fps: 30, resolution: "p1080" });
    lastChannel().send({ type: "keyframe_wanted" });
    await tick();
    expect(handlers.onTargets).not.toHaveBeenCalled();

    answer({ generation: GENERATION });
    handle = await started;
    await tick();
    expect(heldBy).toEqual([handle, handle]);
    expect(handlers.onTargets).toHaveBeenCalledWith({
      bitrateBps: 2_500_000,
      fps: 30,
      resolution: "p1080",
    });
    expect(handlers.onKeyframeWanted).toHaveBeenCalledOnce();

    lastChannel().send({ type: "notice", notice: "slow_upload" });
    lastChannel().send({ type: "viewers", viewers: [VIEWER] });
    expect(handlers.onNotice).toHaveBeenCalledWith("slow_upload");
    expect(handlers.onViewers).toHaveBeenCalledWith([VIEWER]);
  });

  it("drops a malformed event and calls nothing after the end", async () => {
    const handlers = sharerHandlers();
    vi.mocked(invoke).mockResolvedValue({ generation: GENERATION });
    const handle = await startScreenShare(settings, handlers, ENCODER);
    await tick();
    lastChannel().send({ type: "nonsense" });
    lastChannel().send(null);
    expect(handlers.onTargets).not.toHaveBeenCalled();

    lastChannel().send({ type: "ended", reason: "app_locked" });
    expect(handlers.onEnded).toHaveBeenCalledExactlyOnceWith("app_locked");
    lastChannel().send({ type: "keyframe_wanted" });
    lastChannel().send({ type: "ended", reason: "stopped" });
    expect(handlers.onKeyframeWanted).not.toHaveBeenCalled();
    expect(handlers.onEnded).toHaveBeenCalledOnce();

    // A frame pushed after the end is stale without asking Rust.
    vi.mocked(invoke).mockClear();
    await expect(handle.pushFrame(frameMessage(1))).resolves.toBe("stale");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("delivers an end that arrived before the handle", async () => {
    const handlers = sharerHandlers();
    let answer: (value: unknown) => void = () => undefined;
    vi.mocked(invoke).mockReturnValue(new Promise((resolve) => (answer = resolve)));
    const started = startScreenShare(settings, handlers, ENCODER);
    lastChannel().send({ type: "ended", reason: "app_locked" });
    answer({ generation: GENERATION });
    await started;
    await tick();
    expect(handlers.onEnded).toHaveBeenCalledExactlyOnceWith("app_locked");
  });

  it("passes a refusal on and hears nothing of the share that never was", async () => {
    const handlers = sharerHandlers();
    vi.mocked(invoke).mockRejectedValue({ code: "screen_share_not_in_call" });
    const started = startScreenShare(settings, handlers, ENCODER);
    lastChannel().send({ type: "ended", reason: "app_locked" });
    await expect(started).rejects.toEqual({ code: "screen_share_not_in_call" });
    lastChannel().send({ type: "keyframe_wanted" });
    expect(handlers.onEnded).not.toHaveBeenCalled();
    expect(handlers.onKeyframeWanted).not.toHaveBeenCalled();
  });

  it("refuses an answer that is no share number", async () => {
    const answers = [{ generation: "0" }, { generation: 7 }, { generation: "1", x: 1 }, null];
    for (const answer of answers) {
      vi.mocked(invoke).mockResolvedValue(answer);
      await expect(startScreenShare(settings, sharerHandlers(), ENCODER)).rejects.toThrow();
    }
  });
});

describe("a share's handle", () => {
  async function live() {
    vi.mocked(invoke).mockResolvedValue({ generation: GENERATION });
    const handle = await startScreenShare(settings, sharerHandlers(), ENCODER);
    await tick();
    vi.mocked(invoke).mockReset();
    return handle;
  }

  it("pushes a frame message as the raw body and returns what became of it", async () => {
    const handle = await live();
    const message = frameMessage(1, true);
    for (const outcome of ["accepted", "dropped", "stale"] as const) {
      vi.mocked(invoke).mockResolvedValue(outcome);
      await expect(handle.pushFrame(message)).resolves.toBe(outcome);
      expect(invoke).toHaveBeenLastCalledWith("screen_share_push_frame", message);
    }
  });

  it("pushes a frame message as one base64 string on Android", async () => {
    const handle = await live();
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Linux; Android 14)" });
    const message = frameMessage(2, true);
    vi.mocked(invoke).mockResolvedValue("accepted");
    await expect(handle.pushFrame(message)).resolves.toBe("accepted");
    expect(invoke).toHaveBeenLastCalledWith("screen_share_push_frame", {
      frame: base64Of(message),
    });
  });

  it("refuses an outcome it does not know", async () => {
    const handle = await live();
    vi.mocked(invoke).mockResolvedValue("maybe");
    await expect(handle.pushFrame(frameMessage(1))).rejects.toThrow();
  });

  it("passes a refused frame on", async () => {
    const handle = await live();
    vi.mocked(invoke).mockRejectedValue({ code: "screen_share_invalid_frame" });
    await expect(handle.pushFrame(frameMessage(1))).rejects.toEqual({
      code: "screen_share_invalid_frame",
    });
  });

  it("updates the quality with checked settings", async () => {
    const handle = await live();
    vi.mocked(invoke).mockResolvedValue(null);
    const next: ShareSettings = {
      quality: { resolution: "p720", frameRate: 15 },
      stream: { codec: "vp8", width: 1_280, height: 720, fps: 15, audio: false, source: "screen" },
    };
    await handle.update(next);
    expect(invoke).toHaveBeenLastCalledWith("screen_share_update",
      { settings: next },
    );
    const odd = { ...next, quality: { resolution: "p720", frameRate: 20 } };
    await expect(handle.update(odd as unknown as ShareSettings)).rejects.toThrow();
  });

  it("stops, and a share that is over already is no error", async () => {
    const handle = await live();
    vi.mocked(invoke).mockResolvedValue(null);
    await handle.stop();
    expect(invoke).toHaveBeenLastCalledWith("screen_share_stop");
    for (const code of ["screen_share_not_live", "screen_share_not_in_call"]) {
      vi.mocked(invoke).mockRejectedValue({ code });
      await expect(handle.stop()).resolves.toBeUndefined();
    }
    vi.mocked(invoke).mockRejectedValue({ code: "backend_unavailable" });
    await expect(handle.stop()).rejects.toEqual({ code: "backend_unavailable" });
  });
});

describe("going live natively (macOS)", () => {
  const request = {
    surface: "window",
    quality: { resolution: "p1440", frameRate: 60 },
    sound: true,
  } as const;

  it("passes the choice and a channel, and returns the handle", async () => {
    vi.mocked(invoke).mockResolvedValue({ generation: GENERATION });
    const handle = await startNativeScreenShare(request, sharerHandlers());
    expect(handle.generation).toBe(GENERATION);
    expect(invoke).toHaveBeenCalledWith("screen_share_start_native", {
      request,
      events: expect.objectContaining({ id: lastChannel().id }),
    });
  });

  it("refuses a choice outside the presets before it invokes", async () => {
    for (const bad of [
      { ...request, surface: "tab" },
      { ...request, quality: { resolution: "p1080", frameRate: 24 } },
      { ...request, sound: "yes" },
    ]) {
      await expect(
        startNativeScreenShare(bad as unknown as typeof request, sharerHandlers()),
      ).rejects.toThrow();
    }
    expect(invoke).not.toHaveBeenCalled();
  });

  it("tells a capture that stopped on its own, then the end, and nothing after it", async () => {
    vi.mocked(invoke).mockResolvedValue({ generation: GENERATION });
    const handlers = { ...sharerHandlers(), onCaptureEnded: vi.fn() };
    await startNativeScreenShare(request, handlers);
    await tick();
    const channel = lastChannel();
    channel.send({ type: "capture_ended", reason: "source_closed" });
    channel.send({ type: "ended", reason: "stopped" });
    channel.send({ type: "capture_ended", reason: "failed" });
    expect(handlers.onCaptureEnded).toHaveBeenCalledExactlyOnceWith("source_closed");
    expect(handlers.onEnded).toHaveBeenCalledExactlyOnceWith("stopped");
  });

  it("passes a refusal on and hears nothing of the share that never was", async () => {
    vi.mocked(invoke).mockRejectedValue({ code: "screen_share_capture_denied" });
    const handlers = sharerHandlers();
    await expect(startNativeScreenShare(request, handlers)).rejects.toEqual({
      code: "screen_share_capture_denied",
    });
    lastChannel().send({ type: "ended", reason: "stopped" });
    await tick();
    expect(handlers.onEnded).not.toHaveBeenCalled();
  });

  it("changes the source, the quality and the sound, and stops", async () => {
    vi.mocked(invoke).mockResolvedValue({ generation: GENERATION });
    const handle = await startNativeScreenShare(request, sharerHandlers());
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(null);
    await handle.changeSource();
    expect(invoke).toHaveBeenLastCalledWith("screen_share_change_source_native");
    const quality = { resolution: "p720", frameRate: 15 } as const;
    await handle.update({ quality, sound: false });
    expect(invoke).toHaveBeenLastCalledWith("screen_share_update_native", {
      request: { quality, sound: false },
    });
    await expect(
      handle.update({ quality: { resolution: "p720", frameRate: 20 } as never, sound: false }),
    ).rejects.toThrow();
    await handle.stop();
    expect(invoke).toHaveBeenLastCalledWith("screen_share_stop");
    vi.mocked(invoke).mockRejectedValue({ code: "screen_share_capture_cancelled" });
    await expect(handle.changeSource()).rejects.toEqual({
      code: "screen_share_capture_cancelled",
    });
  });

  it("opens the Screen Recording settings", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await openScreenRecordingSettings();
    expect(invoke).toHaveBeenCalledWith("screen_share_open_capture_settings");
  });
});

describe("the events of a watch", () => {
  it("reads each kind", () => {
    expect(parseViewerEvent({ type: "info", info: streamInfo })).toEqual({
      type: "info",
      info: streamInfo,
    });
    expect(parseViewerEvent({ type: "notice", notice: "catching_up" })).toEqual({
      type: "notice",
      notice: "catching_up",
    });
    expect(parseViewerEvent({ type: "ended", reason: "full" })).toEqual({
      type: "ended",
      reason: "full",
    });
  });

  it.each([
    ["an unknown type", { type: "frame" }],
    ["info with a bad generation", { type: "info", info: { ...streamInfo, generation: "-1" } }],
    ["info with an extra key", { type: "info", info: { ...streamInfo, x: 1 } }],
    ["a bare info", { type: "info" }],
    ["an unknown notice", { type: "notice", notice: "hm" }],
    ["an unknown end", { type: "ended", reason: "bored" }],
    ["nothing", undefined],
  ])("takes %s for nothing", (_label, message) => {
    expect(parseViewerEvent(message)).toBeNull();
  });

  it("knows every reason a watch ends", () => {
    for (const reason of [
      "stream_ended",
      "full",
      "not_live",
      "unsupported_codec",
      "unavailable",
      "link_lost",
      "blocked",
      "stopped",
      "call_left",
      "app_locked",
    ]) {
      expect(parseViewerEvent({ type: "ended", reason })).toEqual({ type: "ended", reason });
    }
  });
});

describe("watching", () => {
  const decoders: ScreenShareCodec[] = ["h264_annexb", "vp8"];

  async function watching(handlers = watchHandlers()) {
    vi.mocked(invoke).mockResolvedValue(null);
    const handle = await watchScreenShare(SHARER, decoders, handlers);
    await tick();
    return { handle, handlers, channel: lastChannel() };
  }

  it("passes the sharer, the decoders and a channel", async () => {
    const { handle, channel } = await watching();
    expect(handle.sharer).toEqual(SHARER);
    expect(invoke).toHaveBeenCalledWith("screen_share_watch", {
      sharer: SHARER,
      decoders,
      frames: expect.objectContaining({ id: channel.id }),
      camera: false,
    });
  });

  it("refuses a malformed sharer or decoder before it invokes", async () => {
    await expect(
      watchScreenShare({ accountId: "a", deviceId: "b" }, decoders, watchHandlers()),
    ).rejects.toThrow();
    await expect(
      watchScreenShare(SHARER, ["av1" as unknown as ScreenShareCodec], watchHandlers()),
    ).rejects.toThrow("decoder is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("hands on the info, frames, notices and the end, and nothing after it", async () => {
    const { handlers, channel } = await watching();
    channel.send({ type: "info", info: streamInfo });
    expect(handlers.onInfo).toHaveBeenCalledWith(streamInfo);

    const message = frameMessage(7, true);
    channel.send(message);
    expect(handlers.onFrame).toHaveBeenCalledTimes(1);
    const frame = vi.mocked(handlers.onFrame).mock.calls[0]?.[0] as ViewerFrame;
    expect(frame).toMatchObject({
      keyframe: true,
      codec: "h264_annexb",
      generation: 2n ** 64n - 1n,
      sequence: 7,
      timestampUs: 33_000,
      payloadOffset: 28,
    });
    expect(frame.message).toBe(message);
    expect([...new Uint8Array(frame.message, frame.payloadOffset)]).toEqual([7]);

    channel.send({ type: "notice", notice: "reconnecting" });
    expect(handlers.onNotice).toHaveBeenCalledWith("reconnecting");

    channel.send({ type: "ended", reason: "stream_ended" });
    expect(handlers.onEnded).toHaveBeenCalledExactlyOnceWith("stream_ended");
    channel.send(frameMessage(8));
    channel.send({ type: "notice", notice: "catching_up" });
    channel.send({ type: "ended", reason: "link_lost" });
    expect(handlers.onFrame).toHaveBeenCalledTimes(1);
    expect(handlers.onNotice).toHaveBeenCalledTimes(1);
    expect(handlers.onEnded).toHaveBeenCalledTimes(1);
  });

  it("drops a malformed frame or event, but still counts the frame", async () => {
    const { handlers, channel } = await watching();
    channel.send(new ArrayBuffer(10));
    channel.send({ type: "info" });
    channel.send("nonsense");
    expect(handlers.onFrame).not.toHaveBeenCalled();
    expect(handlers.onInfo).not.toHaveBeenCalled();

    vi.mocked(invoke).mockClear();
    for (let sequence = 1; sequence < ACK_EVERY_FRAMES; sequence += 1) {
      channel.send(sequence % 2 === 0 ? new ArrayBuffer(3) : frameMessage(sequence));
    }
    // One malformed frame came first: eight frames in all so far.
    expect(invoke).toHaveBeenCalledExactlyOnceWith("screen_share_ack_frames", {
      channel: channel.id,
      received: ACK_EVERY_FRAMES,
    });
  });

  it("tells Rust how many frames it received, every few frames", async () => {
    const { channel } = await watching();
    vi.mocked(invoke).mockClear();
    vi.mocked(invoke).mockResolvedValue(null);
    for (let sequence = 1; sequence <= ACK_EVERY_FRAMES * 2 + 3; sequence += 1) {
      channel.send(frameMessage(sequence, sequence === 1));
    }
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ["screen_share_ack_frames", { channel: channel.id, received: ACK_EVERY_FRAMES }],
      ["screen_share_ack_frames", { channel: channel.id, received: ACK_EVERY_FRAMES * 2 }],
    ]);
  });

  it("does not fail a frame because an acknowledgement failed", async () => {
    const { handlers, channel } = await watching();
    vi.mocked(invoke).mockRejectedValue({ code: "backend_unavailable" });
    for (let sequence = 1; sequence <= ACK_EVERY_FRAMES; sequence += 1) {
      channel.send(frameMessage(sequence, sequence === 1));
    }
    await Promise.resolve();
    expect(handlers.onFrame).toHaveBeenCalledTimes(ACK_EVERY_FRAMES);
  });

  it("holds what arrives before the handle, then hands it on in order", async () => {
    const handlers = watchHandlers();
    const order: string[] = [];
    let handle: WatchHandle | undefined;
    const heldBy: Array<WatchHandle | undefined> = [];
    const note = (what: string) => () => {
      order.push(what);
      heldBy.push(handle);
    };
    vi.mocked(handlers.onInfo).mockImplementation(note("info"));
    vi.mocked(handlers.onFrame).mockImplementation(note("frame"));
    vi.mocked(handlers.onEnded).mockImplementation(note("ended"));
    let answer: (value: unknown) => void = () => undefined;
    vi.mocked(invoke).mockReturnValue(new Promise((resolve) => (answer = resolve)));
    const started = watchScreenShare(SHARER, decoders, handlers);
    const channel = lastChannel();
    channel.send({ type: "info", info: streamInfo });
    channel.send(frameMessage(1, true));
    channel.send({ type: "ended", reason: "full" });
    await tick();
    expect(order).toEqual([]);

    vi.mocked(invoke).mockResolvedValue(null);
    answer(null);
    handle = await started;
    await tick();
    expect(order).toEqual(["info", "frame", "ended"]);
    expect(heldBy).toEqual([handle, handle, handle]);
  });

  it("passes a refusal on and hears nothing of the watch that never was", async () => {
    const handlers = watchHandlers();
    vi.mocked(invoke).mockRejectedValue({ code: "screen_share_already_watching" });
    const started = watchScreenShare(SHARER, decoders, handlers);
    const channel = lastChannel();
    channel.send({ type: "info", info: streamInfo });
    await expect(started).rejects.toEqual({ code: "screen_share_already_watching" });
    channel.send({ type: "info", info: streamInfo });
    channel.send(frameMessage(1, true));
    expect(handlers.onInfo).not.toHaveBeenCalled();
    expect(handlers.onFrame).not.toHaveBeenCalled();
  });

  it("pauses, resumes, asks for a keyframe and reports the decoder queue", async () => {
    const { handle, channel } = await watching();
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(null);
    await handle.setVideo(false);
    expect(invoke).toHaveBeenLastCalledWith("screen_share_watch_video",
      { video: false, channel: channel.id },
    );
    await handle.setVideo(true);
    expect(invoke).toHaveBeenLastCalledWith("screen_share_watch_video",
      { video: true, channel: channel.id },
    );
    await handle.requestKeyframe();
    expect(invoke).toHaveBeenLastCalledWith("screen_share_request_keyframe",
      { channel: channel.id },
    );

    handle.reportDecoderQueue(3);
    expect(invoke).toHaveBeenLastCalledWith("screen_share_report_decoder",
      { frames: 3, channel: channel.id },
    );
    handle.reportDecoderQueue(-4);
    expect(invoke).toHaveBeenLastCalledWith("screen_share_report_decoder",
      { frames: 0, channel: channel.id },
    );
    handle.reportDecoderQueue(70_000.9);
    expect(invoke).toHaveBeenLastCalledWith("screen_share_report_decoder",
      { frames: 65_535, channel: channel.id },
    );
  });

  it("takes a late pause or keyframe request for a watch that is over as no error", async () => {
    const { handle } = await watching();
    for (const code of ["screen_share_not_watching", "screen_share_not_in_call"]) {
      vi.mocked(invoke).mockRejectedValue({ code });
      await expect(handle.setVideo(false)).resolves.toBeUndefined();
      await expect(handle.requestKeyframe()).resolves.toBeUndefined();
      await expect(handle.stop()).resolves.toBeUndefined();
    }
    vi.mocked(invoke).mockRejectedValue({ code: "backend_unavailable" });
    await expect(handle.requestKeyframe()).rejects.toEqual({ code: "backend_unavailable" });
  });

  it("reports the decoder queue without waiting for or failing on the answer", async () => {
    const { handle } = await watching();
    vi.mocked(invoke).mockRejectedValue({ code: "backend_unavailable" });
    expect(() => handle.reportDecoderQueue(1)).not.toThrow();
    await Promise.resolve();
  });

  it("stops watching, and hears nothing more", async () => {
    const { handle, handlers, channel } = await watching();
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(null);
    const stopping = handle.stop();
    // A frame and an end that were on their way are not handed on.
    channel.send(frameMessage(9, true));
    channel.send({ type: "ended", reason: "stopped" });
    await stopping;
    expect(invoke).toHaveBeenCalledExactlyOnceWith("screen_share_unwatch",
      { channel: channel.id },
    );
    expect(handlers.onFrame).not.toHaveBeenCalled();
    expect(handlers.onEnded).not.toHaveBeenCalled();
  });
  it("addresses independent camera handles when another watch starts or stops", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    const first = await watchScreenShare(SHARER, decoders, watchHandlers(), true);
    const firstChannel = lastChannel();
    const second = await watchScreenShare(SHARER, decoders, watchHandlers(), true);
    const secondChannel = lastChannel();
    await first.stop();
    expect(invoke).toHaveBeenLastCalledWith("screen_share_unwatch",
      { channel: firstChannel.id },
    );
    await second.setVideo(false);
    expect(invoke).toHaveBeenLastCalledWith("screen_share_watch_video", {
      video: false, channel: secondChannel.id,
    });
    expect(firstChannel.id).not.toBe(secondChannel.id);
  });

});

describe("prepareCameraWatches", () => {
  const peer = { accountId: "a".repeat(64), deviceId: "b".repeat(64) };
  it("passes the join and checked peers, and refuses bad input before invoking", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await prepareCameraWatches("1".repeat(32), [peer]);
    expect(invoke).toHaveBeenCalledWith("screen_share_prepare_cameras",
      { joinId: "1".repeat(32), peers: [peer] });
    await expect(prepareCameraWatches("nope", [peer])).rejects.toThrow();
    await expect(prepareCameraWatches("1".repeat(32), [{ ...peer, deviceId: "x" }]))
      .rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(1);
  });
});
