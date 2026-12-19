// Screen sharing for the scoped preview backend (T13; `src/bridge/screenShareBridge.ts`): the
// sixteen `screen_share_*` commands, the four of a Mac's native capture (SS8), and the
// `screen-share-changed` event, over one state that the commands really change, in the worlds that
// script any (`fixtures/screen-share.mjs`).
//
//   - Who is live: the world's scripted streamers (Aiko, in the Lounge), and this device while it
//     shares. `screen_share_streamers` answers per voice channel, as the channel's signed voice
//     states would, and every change invalidates the channel, so the LIVE badges follow.
//   - Watching: a watch of a scripted sharer answers the stream's info, then loops a short clip of
//     the made-up desktop as real VP8 frames through the watch's channel (the page half,
//     `screen-share-page.mjs`, encodes it). A watch right after a join is refused with
//     `screen_share_sharer_unreachable` while the voice links are still dialing, as the backend
//     refuses a sharer it has no link to yet.
//   - Sharing: a start answers the share's number and, on its channel, the targets to encode at;
//     the scripted viewers join one after the other. Pushed frames are accepted and dropped. A
//     native start (a Mac) stands for the system's picker answering at once; a world can refuse it
//     as macOS does without the Screen Recording permission (`nativeDenied`).
//   - A share or a watch ends `call_left` once this device is not in its call any more (`tick`).
//
// From the console: `__HUB_PREVIEW__.backend.screenShare` has `endStream(personKey)`,
// `startStream(personKey)`, `sharerNotice(kind)`, `viewerNotice(kind)` and `endWatch(reason)`.

import { accountId, channelId, deviceId, spaceId, hexId } from "./ids.mjs";
import { refuse, scope } from "./scoped-context.mjs";

export const SCREEN_SHARE_CHANGED_EVENT = "screen-share-changed";

/** Resolution presets: name, largest size, target bitrate at 30 fps. */
const RESOLUTIONS = [
  ["p720", 1_280, 720, 1_500_000],
  ["p1080", 1_920, 1_080, 2_500_000],
  ["p1440", 2_560, 1_440, 4_000_000],
  ["source", 2_560, 1_440, 4_000_000],
];
/** Frame rates and their bitrate factors. */
const FRAME_RATES = [
  [15, 0.6],
  [30, 1],
  [60, 1.7],
];
/** What the upload of this device is taken to carry, and the relay's share of it for video. */
const UPLOAD_ESTIMATE_BPS = 12_000_000;
const RELAY_BUDGET_BPS = 6_000_000;
const MAX_DIRECT_VIEWERS = 8;

/** The share numbers this mock hands out (u64 decimal text, never zero). */
const SHARE_GENERATION_BASE = 5_000_000_000_000;
const FEED_GENERATION = "7777777777777";

/** The first viewer joins this long after the share went live, each next one this much later. */
const FIRST_VIEWER_MS = 900;
const NEXT_VIEWER_MS = 1_400;

const FRAME_HEADER_BYTES = 40;
const CODEC_VP8 = 3;
const TRACK_CODES = { camera: 1, screen: 2 };

/** One frame message (`src/bridge/screenShareFrame.ts`): 40 bytes of header, then the frame. */
export function frameMessage({ keyframe, track = "screen", encoding = 0, generation, sequence, timestampUs }, payload) {
  const message = new ArrayBuffer(FRAME_HEADER_BYTES + payload.byteLength);
  const view = new DataView(message);
  view.setUint8(0, 1);
  view.setUint8(1, keyframe ? 1 : 0);
  view.setUint8(2, CODEC_VP8);
  view.setUint8(3, TRACK_CODES[track] ?? TRACK_CODES.screen);
  view.setUint8(4, encoding);
  view.setUint8(5, 0);
  view.setBigUint64(8, BigInt(generation), true);
  view.setBigUint64(16, BigInt(sequence), true);
  view.setBigUint64(24, BigInt(timestampUs), true);
  view.setBigUint64(32, 0n, true);
  new Uint8Array(message, FRAME_HEADER_BYTES).set(payload);
  return message;
}

/** The frames-channel batch message (`src/bridge/screenShareFrame.ts`). */
function frameBatch(number, records) {
  const size = 8 + records.reduce((sum, record) => sum + 8 + record.message.byteLength, 0);
  const message = new ArrayBuffer(size);
  const view = new DataView(message);
  view.setUint8(0, 1);
  view.setUint32(4, number, true);
  let at = 8;
  for (const record of records) {
    view.setUint32(at, record.subscription, true);
    view.setUint32(at + 4, record.message.byteLength, true);
    new Uint8Array(message, at + 8).set(new Uint8Array(record.message));
    at += 8 + record.message.byteLength;
  }
  return message;
}

/** The size presets at every frame rate: what each costs and how many viewers it feeds directly. */
export function screenSharePresets({ privacyMode }) {
  return RESOLUTIONS.flatMap(([resolution, maxWidth, maxHeight, target]) =>
    FRAME_RATES.map(([frameRate, factor]) => {
      const targetBps = Math.round(target * factor);
      const budget = privacyMode ? RELAY_BUDGET_BPS : UPLOAD_ESTIMATE_BPS * 0.8;
      return {
        resolution,
        frameRate,
        maxWidth,
        maxHeight,
        targetBps,
        // The Sharp text column is the design's second column (roughly 0.6 of motion).
        sharpTextBps: Math.round(target * factor * 0.6),
        directViewers: Math.min(MAX_DIRECT_VIEWERS, Math.floor(budget / targetBps)),
      };
    }),
  );
}

/** What the encoder is told to aim for at a quality. */
function targetsFor(quality) {
  const resolution = RESOLUTIONS.find(([name]) => name === quality.resolution) ?? RESOLUTIONS[1];
  const target = resolution[3];
  const [, factor] = FRAME_RATES.find(([rate]) => rate === quality.frameRate) ?? FRAME_RATES[1];
  return {
    type: "targets",
    encoding: 0,
    bitrateBps: Math.round(target * factor),
    fps: quality.frameRate,
    resolution: quality.resolution,
  };
}

function samePeer(left, right) {
  return left.accountId === right.accountId && left.deviceId === right.deviceId;
}

function samePlace(left, right) {
  if (left === null || right === null || left.kind !== right.kind) return false;
  return left.kind === "voice"
    ? left.spaceId === right.spaceId && left.channelId === right.channelId
    : left.peerAccountId === right.peerAccountId;
}

/**
 * `context` is the scoped context. `options.feed` is the page half (`clip()` resolves the frames
 * of the loop, `fps` its rate) and `options.setInterval`/`clearInterval` are the timers, so a test
 * can stand in for both.
 */
export function screenShareBackend(context, options = {}) {
  const script = context.world.screenShare ?? {};
  const setTimer = options.setInterval ?? ((callback, ms) => globalThis.setInterval(callback, ms));
  const clearTimer = options.clearInterval ?? ((timer) => globalThis.clearInterval(timer));
  const feedSource = () => options.feed ?? globalThis.__HUB_SCREEN_SHARE_FEED__ ?? null;
  const state = {
    helpRelay: true,
    privacyMode: script?.privacyMode === true,
    // The preview plays a Windows desktop, or a Mac where Rust captures (`capture: "native"`):
    // either captures the system's sound.
    capture: script?.capture ?? "webview",
    nativeCapture: true,
    streamAudio: (script?.capture ?? "webview") !== "none",
    streamVolume: { gainPercent: 100, muted: false },
    live: null,
    frames: null,
    subscriptions: new Map(),
    nextSubscription: 1,
    nextBatch: 0,
    stopped: new Set(),
    started: 0,
  };

  // A real preview restart publishes one new generation; info/frames use that same captured value.
  const remoteGenerations = new Map();
  const generationOf = (peer) => remoteGenerations.get(`${peer.accountId}:${peer.deviceId}`) ?? FEED_GENERATION;

  const localPeer = () => ({
    accountId: context.localAccountId(),
    deviceId: context.localDeviceId(),
  });

  /** Where this device's call is: a voice channel it has media in, or a DM call that runs. */
  function callPlace() {
    const joined = context.state.voice.channel;
    if (joined !== null) {
      return { kind: "voice", spaceId: joined.spaceId, channelId: joined.channelId };
    }
    const peerAccountId = context.dmCallInCall?.() ?? null;
    return peerAccountId === null ? null : { kind: "dm", peerAccountId };
  }

  /** The voice device of a scripted streamer in its channel, `null` while it is not there. */
  function streamerPeer(streamer) {
    if (streamer.peer) return streamer.peer;
    const space = context.state.spaces.find((each) => each.spaceId === spaceId(streamer.space));
    const channel = space?.channels.find(
      (each) => each.channelId === channelId(streamer.space, streamer.channel),
    );
    const participant = channel?.participants.find(
      (each) => each.accountId === accountId(streamer.person),
    );
    return participant === undefined
      ? null
      : { accountId: participant.accountId, deviceId: participant.deviceId };
  }

  /** The scripted streamers still live in the voice channel, as devices. */
  function scriptedIn(space, channel) {
    return (script?.streamers ?? [])
      .filter(
        (streamer) =>
          (streamer.spaceId ?? spaceId(streamer.space)) === space &&
          (streamer.channelId ?? channelId(streamer.space, streamer.channel)) === channel &&
          !state.stopped.has(streamer.person),
      )
      .map(streamerPeer)
      .filter((peer) => peer !== null);
  }

  /** Everyone live in a voice channel: the scripted streamers, and this device sharing there. */
  function streamersIn(space, channel) {
    const live = scriptedIn(space, channel);
    const place = state.live?.place ?? null;
    if (place?.kind === "voice" && place.spaceId === space && place.channelId === channel) {
      live.push(localPeer());
    }
    return live;
  }

  /** The DM peer's device, while the peer shares in a DM call. */
  function dmPeerDevice(peerAccountId) {
    if (script?.dmSharing !== true || state.stopped.has(script.dmPeer)) return null;
    if (accountId(script.dmPeer) !== peerAccountId) return null;
    return { accountId: peerAccountId, deviceId: deviceId(script.dmPeer) };
  }

  const specOf = peer => script.dmSource && accountId(script.dmPeer) === peer.accountId
    ? { source: script.dmSource, portrait: false } : (script.streamers ?? []).find(spec => {
    const source = streamerPeer(spec); return source && samePeer(source, peer);
  });
  /** The streams the call's peers announced, with what each carries. */
  function announcedStreams() {
    const place = callPlace();
    if (place === null) return [];
    // A scripted streamer's stream has sound: the stage shows its volume.
    const info = (generation, peer) => ({
      generation,
      sound: specOf(peer)?.source !== "camera",
      encodings: [{
        id: 0, codec: "vp8", width: 1_280, height: 720, fps: 15,
        bitrateKbps: 2_500, temporalLayers: 0,
      }],
    });
    const trackOf = (peer) => specOf(peer)?.source ?? "screen";
    if (place.kind === "voice") {
      return streamersIn(place.spaceId, place.channelId)
        .filter((peer) => !samePeer(peer, localPeer()))
        .map((sharer) => ({ sharer, track: trackOf(sharer), info: info(generationOf(sharer), sharer) }));
    }
    const peer = dmPeerDevice(place.peerAccountId);
    return peer === null ? []
      : [{ sharer: peer, track: trackOf(peer), info: info(generationOf(peer), peer) }];
  }

  function liveView() {
    if (state.live === null) return null;
    return {
      track: state.live.track,
      generation: state.live.generation,
      quality: { ...state.live.quality },
      stream: { ...state.live.stream },
      viewers: state.live.viewers.map((peer) => ({ peer, parent: null, depth: 1 })),
    };
  }

  function view() {
    return {
      live: liveView() === null ? [] : [liveView()],
      watching: [...state.subscriptions.values()].map((watch) => ({
        sharer: watch.sharer, track: watch.track,
      })),
      streams: announcedStreams(),
    };
  }

  const changed = () => context.emit(SCREEN_SHARE_CHANGED_EVENT, view());

  /** A channel's voice states changed (a device went live or stopped): readers ask again. */
  function invalidate(place) {
    if (place?.kind === "voice") context.invalidate(scope.channel(place.spaceId, place.channelId));
  }

  /** Sends a message on a Tauri channel; a channel that is gone is no error. */
  function send(channel, message) {
    try {
      channel?.onmessage?.(message);
    } catch {
      // The page dropped the listener: nothing to tell.
    }
  }

  function settingsView() {
    return {
      helpRelay: state.helpRelay,
      privacyMode: state.privacyMode,
      uploadEstimateBps: UPLOAD_ESTIMATE_BPS,
      capture: state.capture,
      streamAudio: state.streamAudio,
      streamVolume: { ...state.streamVolume },
      presets: screenSharePresets({ privacyMode: state.privacyMode }),
      cameraEncodings: [
        { id: 0, width: 1_280, height: 720, fps: 30, targetBps: 2_500_000, floorBps: 1_250_000 },
        { id: 1, width: 320, height: 180, fps: 15, targetBps: 150_000, floorBps: 75_000 },
      ],
      camera: true,
      // The host's picker_of: Windows' native capture lists the sources (list), macOS' asks
      // Screen or Window first (kind), the webview's capture leaves it to the system.
      picker: state.capture !== "native" ? "system" : script?.ownPicker === true ? "list" : "kind",
      nativeCapture: script?.ownPicker === true ? state.nativeCapture : null,
    };
  }

  /** The app's own picker's sources (a Windows native capture): drawn pictures, no real screen. */
  function nativeSources(surface) {
    const draw = (hue, label) => {
      if (typeof document === "undefined") return null;
      const canvas = document.createElement("canvas");
      canvas.width = 240;
      canvas.height = 135;
      const context = canvas.getContext("2d");
      if (context === null) return null;
      const sky = context.createLinearGradient(0, 0, 240, 135);
      sky.addColorStop(0, `hsl(${hue} 55% 42%)`);
      sky.addColorStop(1, `hsl(${(hue + 40) % 360} 60% 22%)`);
      context.fillStyle = sky;
      context.fillRect(0, 0, 240, 135);
      context.fillStyle = "rgba(255,255,255,0.85)";
      context.fillRect(0, 0, 240, 14);
      context.fillStyle = "rgba(255,255,255,0.25)";
      context.fillRect(16, 30, 120, 10);
      context.fillRect(16, 48, 160, 8);
      context.fillRect(16, 62, 140, 8);
      context.fillStyle = `hsl(${(hue + 180) % 360} 70% 60%)`;
      context.beginPath();
      context.arc(196, 92, 22, 0, Math.PI * 2);
      context.fill();
      context.fillStyle = "rgba(0,0,0,0.55)";
      context.font = "bold 9px sans-serif";
      context.fillText(label, 6, 10);
      return canvas.toDataURL("image/png");
    };
    if (surface === "monitor") {
      return [
        { id: "m:0:0", surface, title: "", number: 1, width: 2560, height: 1440, minimized: false, thumbnail: draw(210, "") },
        { id: "m:0:1", surface, title: "", number: 2, width: 1920, height: 1080, minimized: false, thumbnail: draw(150, "") },
      ];
    }
    return [
      { id: "w:101", surface, title: "Guild Wars 2", width: 1920, height: 1080, number: null, minimized: false, thumbnail: draw(28, "Guild Wars 2") },
      { id: "w:102", surface, title: "Notes — trip plan.md", width: 1280, height: 860, number: null, minimized: false, thumbnail: draw(260, "Notes") },
      { id: "w:103", surface, title: "Uzun pencere başlığı olan bir uygulama penceresi, kırpılması gerekir", width: 1600, height: 900, number: null, minimized: false, thumbnail: draw(330, "Browser") },
      { id: "w:104", surface, title: "Music", width: 1024, height: 768, number: null, minimized: true, thumbnail: null },
    ];
  }

  /** The voice channel a scripted streamer shares in changed: readers ask again who is live. */
  function invalidateStreamer(personKey) {
    for (const streamer of script?.streamers ?? []) {
      if (streamer.person !== personKey) continue;
      invalidate({
        kind: "voice",
        spaceId: spaceId(streamer.space),
        channelId: channelId(streamer.space, streamer.channel),
      });
    }
  }

  function requireCall() {
    const place = callPlace();
    if (place === null) refuse("screen_share_not_in_call");
    return place;
  }

  // -- This device's own share ------------------------------------------------------------------

  function endLive(reason) {
    const live = state.live;
    if (live === null) return;
    for (const timer of live.timers) clearTimeout(timer);
    state.live = null;
    if (reason !== "stopped") send(live.events, { type: "ended", reason });
    changed();
    invalidate(live.place);
  }

  function scheduleViewers(live) {
    (script?.viewers ?? []).forEach((person, index) => {
      const delay = FIRST_VIEWER_MS + index * NEXT_VIEWER_MS;
      live.timers.push(
        setTimeout(() => {
          if (state.live !== live) return;
          live.viewers.push({ accountId: accountId(person), deviceId: deviceId(person) });
          const viewers = live.viewers.map((peer) => ({ ...peer }));
          send(live.events, { type: "viewers", viewers });
          changed();
        }, delay),
      );
    });
  }

  /** Goes live in `place` with `settings`, telling `events` the targets and the viewers. */
  function goLive(place, track, settings, events) {
    state.started += 1;
    const live = {
      track,
      generation: String(SHARE_GENERATION_BASE + state.started),
      quality: { ...settings.quality },
      stream: { ...settings.stream },
      events,
      viewers: [],
      timers: [],
      place,
    };
    state.live = live;
    send(live.events, targetsFor(live.quality));
    scheduleViewers(live);
    changed();
    invalidate(place);
    return { generation: live.generation };
  }

  /** What a Mac's native capture produces for a request: H.264 at the quality's largest size. */
  function nativeSettings(request) {
    const resolution = RESOLUTIONS.find(([name]) => name === request.quality.resolution);
    const [, width, height] = resolution ?? RESOLUTIONS[1];
    return {
      quality: { ...request.quality },
      stream: {
        codec: "h264_annexb",
        width,
        height,
        fps: request.quality.frameRate,
        audio: request.sound === true,
        low: false,
      },
    };
  }

  // -- Watching -----------------------------------------------------------------------------------

  const currentWatch = watch => state.subscriptions.get(watch.id) === watch;
  const namedWatch = args => state.subscriptions.get(args?.subscription) ?? null;
  function stopWatch(watch) {
    if (watch === null) return;
    if (watch.timer !== null) clearTimer(watch.timer);
    state.subscriptions.delete(watch.id);
  }
  function event(watch, message) {
    send(state.frames, { subscription: watch.id, event: message });
  }
  function unwatch(args) {
    const watch = namedWatch(args);
    if (!watch) refuse("screen_share_not_watching");
    stopWatch(watch); changed(); return null;
  }
  function endWatch(reason, watch) {
    if (watch === null || !currentWatch(watch)) return;
    stopWatch(watch); event(watch, { type: "ended", reason }); changed();
  }
  function isLive(sharer, place) {
    if (place.kind === "voice") {
      return streamersIn(place.spaceId, place.channelId).some((peer) => samePeer(peer, sharer));
    }
    const peer = dmPeerDevice(place.peerAccountId);
    return peer !== null && samePeer(peer, sharer);
  }

  async function startFeed(watch) {
    const feed = feedSource();
    const clip = feed === null ? null
      : await feed.clip(watch.track === "camera" ? watch.portrait ? "portrait" : "camera" : "screen");
    if (clip === null || !currentWatch(watch)) return;
    const spec = specOf(watch.sharer);
    // A scripted tile that is still connecting has no info yet: its tile shows the spinner.
    if (spec?.state === "connecting") return;
    event(watch, {
      type: "info",
      info: {
        generation: watch.generation,
        sound: watch.track !== "camera",
        encodings: [{
          id: 0, codec: "vp8", width: clip.width ?? 1_280, height: clip.height ?? 720,
          fps: feed.fps ?? 15, bitrateKbps: 2_500, temporalLayers: 0,
        }],
      },
    });
    if (spec?.state === "paused") {
      context.later(() => {
        if (!currentWatch(watch)) return;
        event(watch, { type: "serving", generation: watch.generation, encoding: null, reason: 1 });
      }, 100);
    }
    if (spec?.state === "reconnecting") {
      context.later(() => {
        if (currentWatch(watch)) event(watch, { type: "notice", notice: "reconnecting" });
      }, 100);
    }
    if (spec?.state === "cannot-play") {
      context.later(() => endWatch("unsupported_codec", watch), 200);
      return;
    }
    if (spec?.state === "full") {
      context.later(() => endWatch("full", watch), 200);
      return;
    }
    const period = 1_000 / (feed.fps ?? 15);
    watch.timer = setTimer(() => {
      if (!currentWatch(watch) || !watch.video) return;
      const chunk = clip[watch.index % clip.length];
      watch.sequence += 1;
      send(state.frames, frameBatch(state.nextBatch++, [{
        subscription: watch.id,
        message: frameMessage(
          {
            keyframe: chunk.keyframe,
            track: watch.track,
            encoding: 0,
            generation: watch.generation,
            sequence: watch.sequence,
            timestampUs: Math.round(watch.sequence * period * 1_000),
          },
          chunk.data,
        ),
      }]));
      watch.index += 1;
    }, period);
  }

  // The names a call stage must hold: plain, very long, right-to-left, emoji, CJK, no spaces.
  const CALL_NAMES = ["Aiko Tanaka", "Kenji Sato", "Elif Demir", "Mert Kaya",
    "Şule İrem Yılmaz Öztürk"];
  const STRESS_NAMES = ["Aiko Tanaka",
    "Maximilian-Alexander von Hohenzollern-Sigmaringen der Dritte",
    "محمد عبد الرحمن الأنصاري",
    "דניאל כהן-ברקאי",
    "🎮 Pixel Queen 👑🔥",
    "田中太郎さんの非常に長い名前",
    "Wolfeschlegelsteinhausenbergerdorff",
    "Al"];
  const callName = (kind, index) => {
    const names = kind === "stress" ? STRESS_NAMES : CALL_NAMES;
    return names[index % names.length];
  };

  const commands = {
    preview_call_media(args) {
      context.state.voice.pushToTalk = args.ptt === true;
      context.state.voice.mobileError = args.audioError ?? null;
      context.state.voice.mobileMuted = args.nativeMuted ?? null;
      if (args.dm) {
        script.dmSharing = args.cameras > 0; script.dmPeer = context.world.dmCall?.peerKey ?? "aiko";
        script.dmSource = args.screen ? "screen" : "camera"; changed();
        return { route: `/messages/classic/${accountId(script.dmPeer)}` };
      }

      const id = args.groupId ?? context.state.voice.channel?.spaceId ?? spaceId("tokyo");
      const space = context.memberSpace(id), channel = space.channels.find(c => c.channelType === "voice");
      const count = args.roster ?? args.cameras;
      const donor = context.state.spaces.find(s => s.members.filter(m => m.accountId !== context.localAccountId()).length >= count);
      const members = structuredClone((donor ?? space).members.filter(m => m.accountId !== context.localAccountId()).slice(0, count));
      while (members.length < count) members.push({ ...members[0],
        accountId: hexId(`camera-member:${members.length}`), roleIds: [] });
      for (const member of members) {
        if (!space.members.some(existing => existing.accountId === member.accountId)) space.members.push(member);
      }
      if (args.names === "stress") {
        // A card names a friend by their contact name, so the stress names ride on Space members
        // who are no contact: their Space name is what every view then shows.
        const base = members[0];
        members.splice(0, members.length, ...members.map((_, index) => ({ ...structuredClone(base),
          accountId: hexId(`stress-member:${index}`), roleIds: [],
          displayName: callName("stress", index) })));
      }
      channel.participants = members.map((m, i) => ({ accountId: m.accountId,
        deviceId: hexId(`camera:${m.accountId}`), displayName: callName(args.names, i), muted: i === 2, deafened: false, video: i < args.cameras,
        sinceMs: Date.now() - 120_000 + i * 100, via: i % 2 ? "relayed" : "direct" }));
      if (args.joined !== false) {
        const previous = context.state.voice.channel;
        context.state.voice.channel = { spaceId: id, channelId: channel.channelId,
          joinId: previous?.spaceId === id ? previous.joinId : context.nextId("voice-join").slice(0, 32),
          video: false, canShare: true, muted: false, deafened: false };
        channel.participants.push({ ...localPeer(), muted: false, deafened: false, video: false,
          sinceMs: Date.now() - 90_000, via: null });
      } else context.state.voice.channel = null;
      script.streamers = channel.participants.filter(p => p.video).map((p, i) => ({
        peer: { accountId: p.accountId, deviceId: p.deviceId }, spaceId: id, channelId: channel.channelId,
        person: `camera-${i}`, source: "camera", portrait: i === 1,
        state: (args.states ?? [])[i] ?? "live",
      }));
      const screens = channel.participants
        .filter(person => !person.video && person.accountId !== context.localAccountId())
        .slice(0, args.screens ?? (args.screen ? 1 : 0));
      for (const [index, source] of screens.entries()) {
        script.streamers.push({ peer: { accountId: source.accountId, deviceId: source.deviceId },
          spaceId: id, channelId: channel.channelId, person: `screen-${index}`,
          source: "screen", portrait: false, state: args.screenState ?? "live" });
      }
      context.invalidate(scope.channel(id, channel.channelId), scope.space(id));
      context.emit("scoped-voice-changed", { kind: "state" }); changed();
      return { route: args.groupId ? `/messages/groups/${id}` : `/spaces/${id}/channels/${channel.channelId}` };
    },
    screen_share_settings() {
      return settingsView();
    },
    screen_share_set_help_relay(args) {
      state.helpRelay = args.enabled === true;
      return settingsView();
    },
    screen_share_set_stream_volume(args) {
      const gainPercent = args.gainPercent;
      if (!Number.isInteger(gainPercent) || gainPercent < 0 || gainPercent > 200) {
        refuse("screen_share_invalid_settings");
      }
      state.streamVolume = { gainPercent, muted: args.muted === true };
      return settingsView();
    },
    screen_share_state() {
      return view();
    },
    screen_share_streamers(args) {
      const space = context.memberSpace(args.spaceId);
      context.channel(space, args.channelId);
      return { streamers: streamersIn(args.spaceId, args.channelId)
        .filter(peer => samePeer(peer, localPeer()) ? state.live?.track !== "camera" : specOf(peer)?.source !== "camera") };
    },
    screen_share_arm_capture() {
      return null;
    },
    screen_share_disarm_capture() {
      return null;
    },
    screen_share_start(args) {
      const place = requireCall();
      if (state.live !== null) refuse("screen_share_already_live");
      if (args.settings.stream.audio === true && !state.streamAudio) {
        refuse("screen_share_sound_unavailable");
      }
      return goLive(place, args.track, args.settings, args.events);
    },
    screen_share_start_native(args) {
      if (state.capture !== "native") refuse("screen_share_capture_unavailable");
      if (script?.nativeDenied === true) refuse("screen_share_capture_denied");
      const place = requireCall();
      if (state.live !== null) refuse("screen_share_already_live");
      return goLive(place, "screen", nativeSettings(args.request), args.events);
    },
    screen_share_set_native_capture(args) {
      state.nativeCapture = args.enabled === true;
      state.capture = state.nativeCapture ? "native" : "webview";
      changed();
      return settingsView();
    },
    screen_share_native_sources(args) {
      if (state.capture !== "native") refuse("screen_share_capture_unavailable");
      return nativeSources(args.request.surface);
    },
    screen_share_change_source_native() {
      if (state.live === null) refuse("screen_share_not_live");
      return null;
    },
    screen_share_cancel_pick_native() {
      return null;
    },
    screen_share_update_native(args) {
      const live = state.live;
      if (live === null) refuse("screen_share_not_live");
      const settings = nativeSettings(args.request);
      live.quality = settings.quality;
      live.stream = settings.stream;
      send(live.events, targetsFor(live.quality));
      changed();
      return null;
    },
    screen_share_open_capture_settings() {
      return null;
    },
    screen_share_update(args) {
      const live = state.live;
      if (live === null || live.track !== args.track) refuse("screen_share_not_live");
      if (args.settings.stream.audio === true && !state.streamAudio) {
        refuse("screen_share_sound_unavailable");
      }
      live.quality = { ...args.settings.quality };
      live.stream = { ...args.settings.stream };
      send(live.events, targetsFor(live.quality));
      changed();
      return null;
    },
    screen_share_stop(args) {
      if (state.live === null || state.live.track !== args.track) refuse("screen_share_not_live");
      endLive("stopped");
      return null;
    },
    screen_share_push_frames(body) {
      // The raw body is a batch of records; each answers accepted, or stale when nothing is live.
      const bytes = body instanceof ArrayBuffer ? body : null;
      const count = bytes === null || bytes.byteLength < 8 ? 0 : Math.max(1,
        new DataView(bytes).getUint32(4, true) === 0 && state.live === null ? 0 : 1);
      const outcomes = [];
      let at = 8;
      while (bytes !== null && at + 8 <= bytes.byteLength) {
        const length = new DataView(bytes).getUint32(at + 4, true);
        outcomes.push(state.live === null ? "stale" : "accepted");
        at += 8 + length;
      }
      return outcomes.length === 0 ? Array.from({ length: count }, () => "accepted") : outcomes;
    },
    screen_share_open_frames(args) {
      for (const watch of [...state.subscriptions.values()]) stopWatch(watch);
      state.frames = args.frames;
      changed();
      return null;
    },
    screen_share_subscribe(args) {
      const place = requireCall();
      if (samePeer(args.sharer, localPeer())) refuse("screen_share_own_stream");
      // The voice links are still dialing after a join: the sharer cannot be reached yet.
      if (place.kind === "voice" && context.state.voice.linking === true) {
        refuse("screen_share_sharer_unreachable");
      }
      if ([...state.subscriptions.values()].some(watch =>
        samePeer(watch.sharer, args.sharer) && watch.track === args.track)) {
        refuse("screen_share_already_watching");
      }
      const watch = {
        id: state.nextSubscription++,
        track: args.track,
        want: { ...args.want },
        portrait: specOf(args.sharer)?.portrait === true,
        generation: generationOf(args.sharer),
        sharer: { accountId: args.sharer.accountId, deviceId: args.sharer.deviceId },
        place,
        video: args.want.encoding !== null,
        index: 0,
        sequence: 0,
        timer: null,
      };
      state.subscriptions.set(watch.id, watch);
      changed();
      if (!args.decoders.includes("vp8")) {
        context.later(() => endWatch("unsupported_codec", watch), 200);
      } else if (!isLive(watch.sharer, place)) {
        context.later(() => endWatch("not_live", watch), 200);
      } else {
        void startFeed(watch);
      }
      return { subscription: watch.id };
    },
    screen_share_set_subscription(args) {
      const watch = namedWatch(args);
      if (watch === null) refuse("screen_share_not_watching");
      const video = args.want.encoding !== null;
      // Coming back starts at a keyframe: the loop begins with one.
      if (video && !watch.video) watch.index = 0;
      watch.want = { ...args.want };
      watch.video = video;
      changed();
      return null;
    },
    screen_share_request_keyframe(args) {
      const watch = namedWatch(args);
      if (!watch) refuse("screen_share_not_watching");
      watch.index = 0;
      return null;
    },
    screen_share_subscription_status(args) {
      const watch = namedWatch(args);
      if (!watch) refuse("screen_share_not_watching");
      return {
        sharer: watch.sharer,
        track: watch.track,
        generation: watch.generation,
        parent: null,
        depth: 1,
        path: "direct",
        parentRttMs: 12,
        measuredBps: 2_500_000,
        behind: false,
        totals: {
          receivedFrames: watch.sequence, receivedBytes: watch.sequence * 1_000,
          skippedFrames: 0, lateFrames: 0, reparents: 0, relayedFrames: 0,
          relayDropped: 0, relaySkips: 0,
        },
      };
    },
    screen_share_unsubscribe(args) {
      const watch = namedWatch(args);
      if (!watch) refuse("screen_share_not_watching");
      stopWatch(watch); changed(); return null;
    },
    screen_share_unsubscribe_all() {
      for (const watch of [...state.subscriptions.values()]) stopWatch(watch);
      changed(); return null;
    },
    screen_share_ack_frames() {
      return null;
    },
    screen_share_report_stats() {
      return null;
    },
  };

  const controls = {
    watchCount: () => state.subscriptions.size,
    /** A scripted streamer stops sharing. */
    endStream(personKey) {
      state.stopped.add(personKey);
      for (const watch of [...state.subscriptions.values()]) {
        if (!isLive(watch.sharer, watch.place)) endWatch("stream_ended", watch);
      }
      changed();
      invalidateStreamer(personKey);
    },
    /** A scripted streamer goes live again. */
    startStream(personKey) {
      const wasStopped = state.stopped.delete(personKey);
      if (wasStopped) {
        const peer = { accountId: accountId(personKey), deviceId: deviceId(personKey) };
        remoteGenerations.set(`${peer.accountId}:${peer.deviceId}`, (BigInt(generationOf(peer)) + 1n).toString());
      }
      changed();
      invalidateStreamer(personKey);
    },
    /** The share tells its sharer the quality was lowered. */
    sharerNotice(kind) {
      send(state.live?.events, { type: "notice", notice: kind });
    },
    /** The watch tells its viewer the picture stalls. */
    viewerNotice(kind) {
      const watch = [...state.subscriptions.values()].find(each => each.video);
      if (watch) event(watch, { type: "notice", notice: kind });
    },
    /** The watch ends for `reason`. */
    endWatch(reason = "stopped") {
      endWatch(reason, [...state.subscriptions.values()].find((watch) => watch.video));
    },
  };

  return {
    commands,
    controls,
    state,
    /** Once a tick: a share or a watch goes with the call it was in. */
    tick() {
      const place = callPlace();
      if (state.live !== null && !samePlace(state.live.place, place)) endLive("call_left");
      for (const watch of [...state.subscriptions.values()]) {
        if (!samePlace(watch.place, place)) endWatch("call_left", watch);
      }
    },
  };
}
