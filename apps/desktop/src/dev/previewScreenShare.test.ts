// The preview's screen sharing (`e2e/preview/screen-share-backend.mjs`) through the real bridge:
// every mocked answer, event and frame must be one the bridge's strict parsers accept, and the mock
// keeps the backend's rules the UI shows (a watch needs a call and a link to the sharer, a device
// cannot watch itself or watch twice, one share at a time, a stream that ends or a call that is
// left ends the watch and the share for the reason the notices name).

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  buildPreviewWorld,
  createScopedBackend,
  previewIds,
  type PreviewHost,
  type PreviewScenarioName,
} from "../../e2e/preview/index.mjs";
import {
  frameMessage,
  SCREEN_SHARE_CHANGED_EVENT,
  screenSharePresets,
} from "../../e2e/preview/screen-share-backend.mjs";
import { commandErrorCode } from "../bridge/backend";
import { scopedVoiceJoin, scopedVoiceLeave } from "../bridge/scopedVoiceBridge";
import {
  getScreenShareSettings,
  getScreenShareState,
  getScreenShareStreamers,
  parseScreenShareState,
  setScreenShareHelpRelay,
  closeScreenShareFrames,
  DEFAULT_WATCH_WANT,
  startNativeScreenShare,
  startPublication,
  subscribe,
  type EncoderTargets,
  type ShareEndReason,
  type ShareNotice,
  type ShareSettings,
  type SharerHandlers,
  type StreamInfo,
  type StreamPeer,
  type ViewerFrame,
  type ViewerNotice,
  type WatchEndReason,
  type WatchHandlers,
} from "../bridge/screenShareBridge";
import { readFrameMessage } from "../bridge/screenShareFrame";

vi.mock("@tauri-apps/api/core", () => {
  class FakeChannel {
    static instances: FakeChannel[] = [];
    id: number;
    onmessage: (message: unknown) => void = () => undefined;
    constructor() {
      this.id = 300 + FakeChannel.instances.length;
      FakeChannel.instances.push(this);
    }
  }
  return { invoke: vi.fn(), Channel: FakeChannel };
});

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const TOKYO = previewIds.space("tokyo");
const LOUNGE = previewIds.channel("tokyo", "lounge");
const GENERAL = previewIds.channel("tokyo", "general");
const AIKO = previewIds.account("aiko");
const LOCAL = previewIds.localAccountId;

interface Emitted {
  event: string;
  payload: unknown;
}

/** Puts the scenario's scoped backend behind `invoke`; `runScheduled` lands its later effects. */
function installScenario(scenario: PreviewScenarioName) {
  closeScreenShareFrames();
  const emitted: Emitted[] = [];
  const scheduled: (() => void)[] = [];
  const host: PreviewHost = {
    emit: (event, payload) => {
      emitted.push({ event, payload });
    },
    revision: () => 12,
    accountId: () => LOCAL,
    deviceId: () => previewIds.localDeviceId,
    schedule: (callback) => {
      scheduled.push(callback);
    },
  };
  const backend = createScopedBackend(buildPreviewWorld(scenario), host);
  vi.mocked(invoke).mockImplementation((command, args) => backend.invoke(command, args));
  return {
    backend,
    emitted,
    runScheduled() {
      for (const callback of scheduled.splice(0)) callback();
    },
  };
}

async function aiko(): Promise<StreamPeer> {
  const [peer] = await getScreenShareStreamers(TOKYO, LOUNGE);
  if (peer === undefined) throw new Error("Aiko does not share");
  return peer;
}

/** A watch of `sharer` with recording handlers. */
async function watch(sharer: StreamPeer, decoders: Array<"vp8" | "h264_annexb"> = ["vp8"]) {
  const seen = {
    infos: [] as StreamInfo[],
    frames: [] as ViewerFrame[],
    notices: [] as ViewerNotice[],
    ended: [] as WatchEndReason[],
  };
  const handlers: WatchHandlers = {
    onInfo: (info) => seen.infos.push(info),
    onFrame: (frame) => seen.frames.push(frame),
    onNotice: (notice) => seen.notices.push(notice),
    onEnded: (reason) => seen.ended.push(reason),
  };
  const handle = await subscribe(sharer, "screen", DEFAULT_WATCH_WANT, decoders, 40, handlers);
  return { handle, seen };
}

const SHARE: ShareSettings = {
  quality: { resolution: "p1080", frameRate: 30, bestFor: "motion" },
  stream: { codec: "vp8", width: 1_920, height: 1_080, fps: 30, audio: false, low: false },
};

async function share(settings: ShareSettings = SHARE) {
  const seen = {
    targets: [] as EncoderTargets[],
    viewers: [] as StreamPeer[][],
    notices: [] as ShareNotice[],
    ended: [] as ShareEndReason[],
  };
  const handlers: SharerHandlers = {
    onTargets: (targets) => seen.targets.push(targets),
    onKeyframeWanted: () => undefined,
    onNotice: (notice) => seen.notices.push(notice),
    onViewers: (viewers) => seen.viewers.push(viewers),
    onEnded: (reason) => seen.ended.push(reason),
  };
  const handle = await startPublication("screen", settings, handlers, {
    encodings: [{ id: 0, codecString: "avc1.640028", hardwareAsked: true, hardwareSupported: true }],
    cameraFrames: "page",
  });
  return { handle, seen };
}

/** The refusal code of a call that must fail. */
async function refusal(call: Promise<unknown>): Promise<string> {
  try {
    await call;
  } catch (error) {
    return commandErrorCode(error);
  }
  throw new Error("expected a refusal");
}

/** Lets the bridge's after-the-caller delivery and the mock's own promises settle. */
async function settle(ms = 0): Promise<void> {
  await vi.advanceTimersByTimeAsync(ms);
}

const CLIP = [
  { keyframe: true, data: new Uint8Array([1, 2, 3, 4]) },
  { keyframe: false, data: new Uint8Array([5, 6]) },
];

beforeEach(() => {
  vi.useFakeTimers();
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
  vi.mocked(listen).mockResolvedValue(vi.fn());
  vi.stubGlobal("__HUB_SCREEN_SHARE_FEED__", { fps: 15, clip: async () => CLIP });
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("the preview's settings", () => {
  it("answers the settings and every preset in the shape the bridge parses", async () => {
    installScenario("screen-share-voice");
    const settings = await getScreenShareSettings();
    expect(settings.helpRelay).toBe(true);
    expect(settings.privacyMode).toBe(false);
    expect(settings.capture).toBe("webview");
    expect(settings.presets).toHaveLength(12);
    expect(settings.presets.map((preset) => preset.frameRate).slice(0, 3)).toEqual([15, 30, 60]);
  });

  it("keeps Help relay calls and streams, on by default, as it is set", async () => {
    installScenario("screen-share-voice");
    expect((await setScreenShareHelpRelay(false)).helpRelay).toBe(false);
    expect((await getScreenShareSettings()).helpRelay).toBe(false);
    expect((await setScreenShareHelpRelay(true)).helpRelay).toBe(true);
  });

  it("feeds fewer viewers directly in privacy mode, at every preset", async () => {
    installScenario("screen-share-privacy");
    const settings = await getScreenShareSettings();
    expect(settings.privacyMode).toBe(true);
    const normal = screenSharePresets({ privacyMode: false });
    for (const [index, preset] of settings.presets.entries()) {
      expect(preset.directViewers).toBeLessThanOrEqual(normal[index]?.directViewers ?? 0);
    }
    const p1080 = settings.presets.find((p) => p.resolution === "p1080" && p.frameRate === 30);
    const p1080Normal = normal.find((p) => p.resolution === "p1080" && p.frameRate === 30);
    expect(p1080?.directViewers).toBeLessThan(p1080Normal?.directViewers ?? 0);
  });

  it("says a device that cannot capture cannot capture", async () => {
    installScenario("screen-share-unsupported");
    expect((await getScreenShareSettings()).capture).toBe("none");
  });
});

describe("who is live", () => {
  it("lists Aiko in the Lounge and nobody in a text channel", async () => {
    installScenario("screen-share-voice");
    expect(await getScreenShareStreamers(TOKYO, LOUNGE)).toEqual([
      { accountId: AIKO, deviceId: expect.any(String) },
    ]);
    expect(await getScreenShareStreamers(TOKYO, GENERAL)).toEqual([]);
  });

  it("lists her from a channel this device is not in, for the channel list's badges", async () => {
    installScenario("screen-share-away");
    expect(await getScreenShareStreamers(TOKYO, LOUNGE)).toHaveLength(1);
    expect((await getScreenShareState()).streams).toEqual([]);
  });

  it("ends and restarts her stream from the console, and tells the readers to ask again", async () => {
    const { backend, emitted } = installScenario("screen-share-voice");
    backend.screenShare.endStream("aiko");
    expect(await getScreenShareStreamers(TOKYO, LOUNGE)).toEqual([]);
    const invalidation = (kind: string) =>
      emitted.filter(
        (entry) =>
          entry.event === "app-state-changed" &&
          JSON.stringify(entry.payload).includes(`"kind":"${kind}"`) &&
          JSON.stringify(entry.payload).includes(LOUNGE),
      );
    expect(invalidation("spaceChannel").length).toBeGreaterThan(0);
    expect(emitted.some((entry) => entry.event === SCREEN_SHARE_CHANGED_EVENT)).toBe(true);
    backend.screenShare.startStream("aiko");
    expect(await getScreenShareStreamers(TOKYO, LOUNGE)).toHaveLength(1);
  });

  it("announces every change with a state the bridge parses", async () => {
    const { backend, emitted } = installScenario("screen-share-voice");
    backend.screenShare.endStream("aiko");
    const changes = emitted.filter((entry) => entry.event === SCREEN_SHARE_CHANGED_EVENT);
    expect(changes.length).toBeGreaterThan(0);
    for (const change of changes) expect(() => parseScreenShareState(change.payload)).not.toThrow();
  });

  it("announces the streams of the call this device is in", async () => {
    installScenario("screen-share-voice");
    const state = await getScreenShareState();
    expect(state.live).toHaveLength(0);
    expect(state.watching).toEqual([]);
    expect(state.streams.map((stream) => stream.sharer.accountId)).toEqual([AIKO]);
  });
});

describe("watching", () => {
  it("answers the stream's info, then frames the bridge's reader accepts", async () => {
    installScenario("screen-share-voice");
    const sharer = await aiko();
    const { seen } = await watch(sharer);
    await settle(400);
    expect(seen.infos).toHaveLength(1);
    expect(seen.infos[0]?.encodings[0]).toMatchObject({ codec: "vp8", width: 1_280, height: 720, fps: 15 });
    expect(seen.frames.length).toBeGreaterThanOrEqual(3);
    expect(seen.frames[0]?.keyframe).toBe(true);
    expect(seen.frames[1]?.keyframe).toBe(false);
    expect(seen.frames[2]?.keyframe).toBe(true);
    expect(seen.frames.map((frame) => frame.sequence)).toEqual(
      seen.frames.map((_, index) => index + 1),
    );
    expect(seen.frames[0]?.codec).toBe("vp8");
  });

  it("refuses a watch outside a call", async () => {
    installScenario("screen-share-away");
    const sharer = (await getScreenShareStreamers(TOKYO, LOUNGE))[0];
    if (sharer === undefined) throw new Error("no sharer");
    expect(await refusal(watch(sharer))).toBe("screen_share_not_in_call");
  });

  it("refuses a sharer the voice links do not reach yet, and lets a retry through once they do", async () => {
    const { runScheduled } = installScenario("screen-share-away");
    const sharer = (await getScreenShareStreamers(TOKYO, LOUNGE))[0];
    if (sharer === undefined) throw new Error("no sharer");
    await scopedVoiceJoin(TOKYO, LOUNGE);
    expect(await refusal(watch(sharer))).toBe("screen_share_sharer_unreachable");
    runScheduled();
    const { seen } = await watch(sharer);
    await settle(200);
    expect(seen.infos).toHaveLength(1);
  });

  it("refuses to watch this device's own stream and to watch the same sharer twice", async () => {
    installScenario("screen-share-voice");
    const own: StreamPeer = { accountId: LOCAL, deviceId: previewIds.localDeviceId };
    expect(await refusal(watch(own))).toBe("screen_share_own_stream");
    const sharer = await aiko();
    await watch(sharer);
    expect(await refusal(watch(sharer))).toBe("screen_share_already_watching");
  });

  it("ends a watch whose codec this device does not decode, in words of its own", async () => {
    const { runScheduled } = installScenario("screen-share-voice");
    const { seen } = await watch(await aiko(), ["h264_annexb"]);
    runScheduled();
    await settle(0);
    expect(seen.ended).toEqual(["unsupported_codec"]);
    expect(seen.infos).toEqual([]);
  });

  it("ends a watch of someone who is not live, and of a stream that ends", async () => {
    const { backend, runScheduled } = installScenario("screen-share-voice");
    const sharer = await aiko();
    const { seen } = await watch(sharer);
    await settle(50);
    backend.screenShare.endStream("aiko");
    await settle(0);
    expect(seen.ended).toEqual(["stream_ended"]);
    const again = await watch(sharer);
    runScheduled();
    await settle(0);
    expect(again.seen.ended).toEqual(["not_live"]);
  });

  it("ends a watch with call_left once this device leaves its call", async () => {
    const { backend } = installScenario("screen-share-voice");
    const { seen } = await watch(await aiko());
    await settle(50);
    await scopedVoiceLeave();
    backend.tick();
    await settle(0);
    expect(seen.ended).toEqual(["call_left"]);
  });

  it("pauses the frames while the stage is hidden and starts again at a keyframe", async () => {
    installScenario("screen-share-voice");
    const { handle, seen } = await watch(await aiko());
    await settle(300);
    await handle.setWant({ ...DEFAULT_WATCH_WANT, encoding: null });
    const paused = seen.frames.length;
    await settle(600);
    expect(seen.frames.length).toBe(paused);
    await handle.setWant(DEFAULT_WATCH_WANT);
    await settle(200);
    expect(seen.frames.length).toBeGreaterThan(paused);
    expect(seen.frames[paused]?.keyframe).toBe(true);
  });

  it("tells the viewer the picture stalls and lets the console end the watch", async () => {
    const { backend } = installScenario("screen-share-voice");
    const { seen } = await watch(await aiko());
    await settle(50);
    backend.screenShare.viewerNotice("catching_up");
    backend.screenShare.viewerNotice("reconnecting");
    backend.screenShare.endWatch("link_lost");
    await settle(0);
    expect(seen.notices).toEqual(["catching_up", "reconnecting"]);
    expect(seen.ended).toEqual(["link_lost"]);
  });

  it("stops the watch and says nobody watches", async () => {
    installScenario("screen-share-voice");
    const { handle } = await watch(await aiko());
    expect((await getScreenShareState()).watching).toHaveLength(1);
    await handle.stop();
    expect((await getScreenShareState()).watching).toHaveLength(0);
  });
});

describe("sharing", () => {
  it("answers the share's number, then the targets to encode at, then the viewers one by one", async () => {
    installScenario("screen-share-voice");
    const { handle, seen } = await share();
    expect(handle.generation).toMatch(/^[0-9]+$/u);
    await settle(0);
    expect(seen.targets).toEqual([{ encoding: 0, bitrateBps: 2_500_000, fps: 30, resolution: "p1080" }]);
    await settle(1_000);
    expect(seen.viewers.at(-1)?.map((peer) => peer.accountId)).toEqual([AIKO]);
    await settle(1_500);
    expect(seen.viewers.at(-1)).toHaveLength(2);
    const state = await getScreenShareState();
    expect(state.live[0]?.viewers).toHaveLength(2);
    expect(state.live[0]?.quality).toEqual({ resolution: "p1080", frameRate: 30,
      bestFor: "motion" });
  });

  it("shows this device among the streamers of its channel while it shares", async () => {
    installScenario("screen-share-voice");
    await share();
    const streamers = await getScreenShareStreamers(TOKYO, LOUNGE);
    expect(streamers.map((peer) => peer.accountId).sort()).toEqual([AIKO, LOCAL].sort());
  });

  it("refuses a second share while one is live, and a share outside a call", async () => {
    installScenario("screen-share-voice");
    await share();
    expect(await refusal(share())).toBe("screen_share_already_live");
    installScenario("screen-share-away");
    expect(await refusal(share())).toBe("screen_share_not_in_call");
  });

  it("changes the quality and gives the encoder new targets", async () => {
    installScenario("screen-share-voice");
    const { handle, seen } = await share();
    await settle(0);
    await handle.update({
      quality: { resolution: "p720", frameRate: 15, bestFor: "motion" },
      stream: { codec: "vp8", width: 1_280, height: 720, fps: 15, audio: false, low: false },
    });
    await settle(0);
    expect(seen.targets.at(-1)).toEqual({ encoding: 0, bitrateBps: 900_000, fps: 15, resolution: "p720" });
    expect((await getScreenShareState()).live[0]?.quality).toEqual({
      resolution: "p720",
      frameRate: 15,
      bestFor: "motion",
    });
  });

  it("delivers the notices of the console once each", async () => {
    const { backend } = installScenario("screen-share-voice");
    const { seen } = await share();
    await settle(0);
    backend.screenShare.sharerNotice("path_pressure");
    backend.screenShare.sharerNotice("relay_budget");
    await settle(0);
    expect(seen.notices).toEqual(["path_pressure", "relay_budget"]);
  });

  it("stops without a word, and a stopped share is over for the streamers list", async () => {
    installScenario("screen-share-voice");
    const { handle, seen } = await share();
    await settle(0);
    await handle.stop();
    await settle(0);
    expect(seen.ended).toEqual([]);
    expect((await getScreenShareState()).live).toHaveLength(0);
    expect(await getScreenShareStreamers(TOKYO, LOUNGE)).toHaveLength(1);
    await settle(3_000);
    expect(seen.viewers).toEqual([]);
  });

  it("ends the share with call_left once this device leaves its call", async () => {
    const { backend } = installScenario("screen-share-voice");
    const { seen } = await share();
    await settle(0);
    await scopedVoiceLeave();
    backend.tick();
    await settle(0);
    expect(seen.ended).toEqual(["call_left"]);
    expect((await getScreenShareState()).live).toHaveLength(0);
  });
});

describe("sharing from a Mac", () => {
  const request = {
    surface: "window",
    quality: { resolution: "p720", frameRate: 15, bestFor: "motion" },
    sound: true,
  } as const;
  const handlers = (): SharerHandlers => ({
    onTargets: () => undefined,
    onKeyframeWanted: () => undefined,
    onNotice: () => undefined,
    onViewers: () => undefined,
    onEnded: () => undefined,
  });

  it("says the Mac captures natively, with sound", async () => {
    installScenario("screen-share-native");
    const settings = await getScreenShareSettings();
    expect(settings.capture).toBe("native");
    expect(settings.streamAudio).toBe(true);
  });

  it("goes live, changes the source and the quality, and stops", async () => {
    installScenario("screen-share-native");
    const handle = await startNativeScreenShare(request, handlers());
    const live = (await getScreenShareState()).live[0];
    expect(live?.stream).toEqual({
      codec: "h264_annexb",
      width: 1_280,
      height: 720,
      fps: 15,
      audio: true,
      low: false,
    });
    await handle.changeSource();
    await handle.update({ quality: { resolution: "p1080", frameRate: 30, bestFor: "motion" }, sound: false });
    expect((await getScreenShareState()).live[0]?.stream.audio).toBe(false);
    await handle.stop();
    expect((await getScreenShareState()).live).toHaveLength(0);
  });

  it("refuses the capture where Screen Recording is not allowed, and on a webview device", async () => {
    installScenario("screen-share-native-denied");
    expect(await refusal(startNativeScreenShare(request, handlers()))).toBe(
      "screen_share_capture_denied",
    );
    installScenario("screen-share-voice");
    expect(await refusal(startNativeScreenShare(request, handlers()))).toBe(
      "screen_share_capture_unavailable",
    );
  });
});

describe("the frames the preview sends", () => {
  it("are messages the bridge's reader reads back whole", () => {
    const payload = new Uint8Array([9, 8, 7]);
    const message = frameMessage(
      { keyframe: true, generation: "7777777777777", sequence: 5, timestampUs: 333_000 },
      payload,
    );
    const frame = readFrameMessage(message);
    expect(frame).not.toBeNull();
    expect(frame?.header).toEqual({
      keyframe: true,
      codec: "vp8",
      track: "screen",
      encoding: 0,
      temporal: 0,
      generation: 7_777_777_777_777n,
      sequence: 5,
      timestampUs: 333_000,
      captureUnixUs: 0,
    });
    expect([...new Uint8Array(message, frame?.payloadOffset)]).toEqual([9, 8, 7]);
  });

  it("carry a delta frame as one", () => {
    const message = frameMessage(
      { keyframe: false, generation: "1", sequence: 1, timestampUs: 0 },
      new Uint8Array([1]),
    );
    expect(readFrameMessage(message)?.header.keyframe).toBe(false);
  });
});
