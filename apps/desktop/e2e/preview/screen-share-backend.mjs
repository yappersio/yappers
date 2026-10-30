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

const FRAME_HEADER_BYTES = 28;
const CODEC_VP8 = 3;

/** One frame message (`src/bridge/screenShareFrame.ts`): 28 bytes of header, then the frame. */
export function frameMessage({ keyframe, generation, sequence, timestampUs }, payload) {
  const message = new ArrayBuffer(FRAME_HEADER_BYTES + payload.byteLength);
  const view = new DataView(message);
  view.setUint8(0, 1);
  view.setUint8(1, keyframe ? 1 : 0);
  view.setUint8(2, CODEC_VP8);
  view.setUint8(3, 0);
  view.setBigUint64(4, BigInt(generation), true);
  view.setBigUint64(12, BigInt(sequence), true);
  view.setBigUint64(20, BigInt(timestampUs), true);
  new Uint8Array(message, FRAME_HEADER_BYTES).set(payload);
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
    streamAudio: (script?.capture ?? "webview") !== "none",
    streamVolume: { gainPercent: 100, muted: false },
    live: null,
    watch: null,
    watches: new Map(),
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
      codec: "vp8",
      width: 1_280,
      height: 720,
      fps: 15,
      audio: specOf(peer)?.source !== "camera",
      source: specOf(peer)?.source ?? "screen",
    });
    if (place.kind === "voice") {
      return streamersIn(place.spaceId, place.channelId)
        .filter((peer) => !samePeer(peer, localPeer()))
        .map((sharer) => ({ sharer, info: info(generationOf(sharer), sharer) }));
    }
    const peer = dmPeerDevice(place.peerAccountId);
    return peer === null ? [] : [{ sharer: peer, info: info(generationOf(peer), peer) }];
  }

  function liveView() {
    if (state.live === null) return null;
    return {
      generation: state.live.generation,
      quality: { ...state.live.quality },
      stream: { ...state.live.stream },
      viewers: state.live.viewers.map((peer) => ({ peer, parent: null, depth: 1 })),
    };
  }

  function view() {
    return { live: liveView(), watching: state.watch?.sharer ?? null, streams: announcedStreams() };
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
      camera: true,
    };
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
  function goLive(place, settings, events) {
    state.started += 1;
    const live = {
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
        source: "screen",
      },
    };
  }

  // -- Watching -----------------------------------------------------------------------------------

  const channelOf = value => value.id;
  const currentWatch = watch => state.watches.get(watch.channel) === watch;
  const namedWatch = args => state.watches.get(args?.channel) ?? null;
  function stopWatch(watch = state.watch) {
    if (watch === null) return;
    if (watch.timer !== null) clearTimer(watch.timer);
    state.watches.delete(watch.channel);
    if (state.watch === watch) state.watch = null;
  }
  function unwatch(args) {
    const watch = namedWatch(args);
    if (!watch) refuse("screen_share_not_watching");
    stopWatch(watch); changed(); return null;
  }
  function endWatch(reason, watch = state.watch) {
    if (watch === null) return;
    stopWatch(watch); send(watch.frames, { type: "ended", reason }); changed();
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
    const clip = feed === null ? null : await feed.clip(watch.camera ? watch.portrait ? "portrait" : "camera" : "screen");
    if (clip === null || !currentWatch(watch)) return;
    send(watch.frames, {
      type: "info",
      info: {
        generation: watch.generation,
        codec: "vp8",
        width: clip.width ?? 1_280,
        height: clip.height ?? 720,
        fps: feed.fps ?? 15,
        audio: !watch.camera,
        source: watch.camera ? "camera" : "screen",
      },
    });
    const period = 1_000 / (feed.fps ?? 15);
    watch.timer = setTimer(() => {
      if (!currentWatch(watch) || !watch.video) return;
      const chunk = clip[watch.index % clip.length];
      watch.sequence += 1;
      send(
        watch.frames,
        frameMessage(
          {
            keyframe: chunk.keyframe,
            generation: watch.generation,
            sequence: watch.sequence,
            timestampUs: Math.round(watch.sequence * period * 1_000),
          },
          chunk.data,
        ),
      );
      watch.index += 1;
    }, period);
  }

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
      channel.participants = members.map((m, i) => ({ accountId: m.accountId,
        deviceId: hexId(`camera:${m.accountId}`), displayName: ["Aiko Tanaka", "Kenji Sato", "Elif Demir", "Mert Kaya", "\u015eule \u0130rem Y\u0131lmaz \u00d6zt\u00fcrk"][i % 5], muted: i === 2, deafened: false, video: i < args.cameras,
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
      }));
      if (args.screen) {
        const source = channel.participants.find(person => !person.video && person.accountId !== context.localAccountId());
        script.streamers.push({ peer: { accountId: source.accountId, deviceId: source.deviceId }, spaceId: id, channelId: channel.channelId,
          person: "screen", source: "screen", portrait: false });
      }
      context.invalidate(scope.channel(id, channel.channelId), scope.space(id));
      context.emit("scoped-voice-changed", { kind: "state" }); changed();
      return { route: args.groupId ? `/messages/groups/${id}` : `/spaces/${id}/channels/${channel.channelId}` };
    },
    screen_share_prepare_cameras(args) {
      if (context.state.voice.channel?.joinId !== args.joinId) refuse("screen_share_not_in_call");
      if (args.peers.length > 4) refuse("screen_share_already_watching");
      return null;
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
        .filter(peer => samePeer(peer, localPeer()) ? state.live?.stream.source !== "camera" : specOf(peer)?.source !== "camera") };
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
      return goLive(place, args.settings, args.events);
    },
    screen_share_start_native(args) {
      if (state.capture !== "native") refuse("screen_share_capture_unavailable");
      if (script?.nativeDenied === true) refuse("screen_share_capture_denied");
      const place = requireCall();
      if (state.live !== null) refuse("screen_share_already_live");
      return goLive(place, nativeSettings(args.request), args.events);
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
      if (live === null) refuse("screen_share_not_live");
      if (args.settings.stream.audio === true && !state.streamAudio) {
        refuse("screen_share_sound_unavailable");
      }
      live.quality = { ...args.settings.quality };
      live.stream = { ...args.settings.stream };
      send(live.events, targetsFor(live.quality));
      changed();
      return null;
    },
    screen_share_stop() {
      if (state.live === null) refuse("screen_share_not_live");
      endLive("stopped");
      return null;
    },
    screen_share_push_frame() {
      return state.live === null ? "stale" : "accepted";
    },
    screen_share_watch(args) {
      const place = requireCall();
      if (samePeer(args.sharer, localPeer())) refuse("screen_share_own_stream");
      // The voice links are still dialing after a join: the sharer cannot be reached yet.
      if (place.kind === "voice" && context.state.voice.linking === true) {
        refuse("screen_share_sharer_unreachable");
      }
      if ([...state.watches.values()].some(watch => samePeer(watch.sharer, args.sharer))) {
        refuse("screen_share_already_watching");
      }
      if (args.camera && state.watches.size >= 4) refuse("screen_share_already_watching");
      if (!args.camera) for (const watch of [...state.watches.values()]) stopWatch(watch);
      else stopWatch();
      const watch = {
        channel: channelOf(args.frames), camera: args.camera === true,
        portrait: specOf(args.sharer)?.portrait === true,
        generation: generationOf(args.sharer),
        sharer: { accountId: args.sharer.accountId, deviceId: args.sharer.deviceId },
        frames: args.frames,
        place,
        video: true,
        index: 0,
        sequence: 0,
        timer: null,
      };
      state.watches.set(watch.channel, watch);
      if (!watch.camera) state.watch = watch;
      changed();
      if (!args.decoders.includes("vp8")) {
        context.later(() => currentWatch(watch) && endWatch("unsupported_codec", watch), 200);
      } else if (!isLive(watch.sharer, place)) {
        context.later(() => currentWatch(watch) && endWatch("not_live", watch), 200);
      } else {
        void startFeed(watch);
      }
      return null;
    },
    screen_share_unwatch: unwatch,
    screen_share_stop_watches() {
      for (const watch of [...state.watches.values()]) stopWatch(watch);
      changed(); return null;
    },
    screen_share_watch_video(args) {
      const watch = namedWatch(args);
      if (watch === null) refuse("screen_share_not_watching");
      // Coming back starts at a keyframe: the loop begins with one.
      if (args.video === true && !watch.video) watch.index = 0;
      watch.video = args.video === true;
      return null;
    },
    screen_share_request_keyframe(args) {
      const watch = namedWatch(args);
      if (!watch) refuse("screen_share_not_watching");
      watch.index = 0;
      return null;
    },
    screen_share_report_decoder() {
      return null;
    },
    screen_share_ack_frames() {
      return null;
    },
  };

  const controls = {
    watchCount: () => state.watches.size,
    /** A scripted streamer stops sharing. */
    endStream(personKey) {
      state.stopped.add(personKey);
      for (const watch of [...state.watches.values()]) {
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
      send(state.watch?.frames, { type: "notice", notice: kind });
    },
    /** The watch ends for `reason`. */
    endWatch,
  };

  return {
    commands,
    controls,
    state,
    /** Once a tick: a share or a watch goes with the call it was in. */
    tick() {
      const place = callPlace();
      if (state.live !== null && !samePlace(state.live.place, place)) endLive("call_left");
      for (const watch of [...state.watches.values()]) {
        if (!samePlace(watch.place, place)) endWatch("call_left", watch);
      }
    },
  };
}
