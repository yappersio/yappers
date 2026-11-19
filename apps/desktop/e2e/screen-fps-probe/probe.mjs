// The off-screen window/tab screen-share frame-rate probe (owner report 2026-11-19).
//
// The harness imports this module into the runtime-e2e app's own page and calls
// `runProbe`. It exercises the production capture, encoder and push-pipeline
// modules against a real WebView2 capture, with a stand-in push sink that only
// counts records (no peer is needed to answer "is the capture or our pipeline
// the bottle neck?").
//
//   const result = await import("/e2e/probe.js").then((m) => m.runProbe({
//     surface: "window", seconds: 20,
//   }));
//
// `surface` is the `getDisplayMedia` hint; the source itself is chosen by
// Chromium's auto-select switches (the harness passes one per launch).
//
// The page-side `delivered` counter sits between the capture track and the
// encode worker, so the table separates "the capture produced a frame" from
// "the encoder saw it" and "the pipeline sent it".

import {
  armScreenCapture,
  disarmScreenCapture,
  getScreenShareSettings,
} from "../../src/bridge/screenShareBridge";
import { readFrameBatch } from "../../src/bridge/screenShareFrame";
import {
  browserProbeEnvironment,
  probeScreenShareCapabilities,
} from "../../src/features/screenShare/capabilityProbe";
import { createEncodeClient } from "../../src/features/screenShare/encodeClient";
import { createPushPipeline } from "../../src/features/screenShare/pushPipeline";
import { insideCap, screenCapture } from "../../src/features/screenShare/screenCapture";

/** The host's table when the settings command cannot answer (the probe still measures capture). */
const FALLBACK_PRESETS = [{
  resolution: "p1080",
  frameRate: 60,
  maxWidth: 1920,
  maxHeight: 1080,
  targetBps: 7_000_000,
  sharpTextBps: 4_000_000,
  directViewers: 0,
}];

function settingsOf(track) {
  const settings = track.getSettings();
  return {
    frameRate: settings.frameRate ?? null,
    width: settings.width ?? null,
    height: settings.height ?? null,
    displaySurface: settings.displaySurface ?? null,
    deviceId: settings.deviceId ?? null,
  };
}

function delay(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/** The window fixture's own rAF counter, when the harness installed its canvas. */
function fixtureFrames() {
  const read = globalThis.__fpsFixtureFrames;
  return typeof read === "function" ? read() : null;
}

async function hostSettings() {
  try {
    // The capture guard is installed when the account becomes ready; the probe
    // starts right after creating its account, so give the guard a moment.
    for (let attempt = 0; attempt < 60; attempt += 1) {
      const settings = await getScreenShareSettings();
      if (settings.capture !== "none") return settings;
      await delay(500);
    }
    return await getScreenShareSettings();
  } catch (error) {
    console.warn("screen fps probe: screen_share_settings failed, using the fallback preset", error);
    return {
      presets: FALLBACK_PRESETS,
      capture: "webview",
      camera: false,
      cameraEncodings: [],
    };
  }
}

/** The picker is armed by the host when it is there; a plain browser probe runs without it. */
async function tryArm() {
  try {
    await armScreenCapture();
  } catch {
    // Outside the app: the picker does not need the host's guard.
  }
}

async function tryDisarm() {
  try {
    await disarmScreenCapture();
  } catch {
    // Matching `tryArm`.
  }
}

/**
 * Runs one capture/encode/push measurement. Resolves with the per-second rows
 * and the overall totals after `seconds` seconds.
 */
export async function runProbe({
  surface = "window",
  seconds = 20,
  bestFor = "motion",
} = {}) {
  const settings = await hostSettings();
  const environment = browserProbeEnvironment();
  // A runtime-e2e client creates its account through commands and the host's
  // permission hook may not be installed, so its settings say `none`. The
  // capture and encoder code is the same; probe it when the webview itself can
  // capture, and keep the host's answer in the result.
  const captureKind =
    settings.capture === "none" && environment.hasCapture ? "webview" : settings.capture;
  const capabilities = await probeScreenShareCapabilities(
    settings.presets,
    captureKind,
    environment,
    false,
    [],
  );
  // The owner's 60 fps choice, at the largest size this device's probe offers.
  const sixty = capabilities.presets.filter(
    (each) => each.frameRate === 60 && each.encoder !== null,
  );
  const preset =
    sixty.find((each) => each.resolution === "p1080") ??
    sixty.find((each) => each.resolution === "p720") ??
    sixty[0];
  if (preset === undefined) {
    throw new Error(
      `this device has no H.264/VP8 60 fps encoder for the probe: ` +
        `capture=${settings.capture} hasCapture=${environment.hasCapture} ` +
        `hasEncoder=${typeof VideoEncoder !== "undefined"} ` +
        `hasProcessor=${typeof MediaStreamTrackProcessor !== "undefined"} ` +
        JSON.stringify(
          capabilities.presets.map((each) => ({
            resolution: each.resolution,
            frameRate: each.frameRate,
            codec: each.encoder?.codecString ?? null,
          })),
        ),
    );
  }

  const capture = screenCapture({
    arm: tryArm,
    disarm: tryDisarm,
    getDisplayMedia: (options) => navigator.mediaDevices.getDisplayMedia(options),
  });
  const captured = await capture.open(
    {
      surface,
      capabilities,
      quality: { resolution: "p1080", frameRate: 60, bestFor },
      bestFor,
    },
    preset,
  );
  if (!captured.ok) {
    throw new Error(`capture failed: ${JSON.stringify(captured.failure)}`);
  }

  const track = captured.track;
  const screenCap = capture.cap(preset, null);
  const sourceSize = insideCap(captured.size, screenCap)
    ? captured.size
    : await capture.constrain(track, screenCap, preset.frameRate);
  const cap = capture.cap(preset, null);
  const size = capture.encodeSize(sourceSize, cap);
  track.contentHint = capture.hint(bestFor);

  /** Frames the encode worker read from the capture: the production delivery count. */
  let delivered = 0;
  let capturedByWorker = 0;
  let given = 0;
  let encoded = 0;
  let sent = 0;
  let batches = 0;
  let keyframes = 0;
  let bytes = 0;
  let encodeMsTotal = 0;
  let pipelineDropped = 0;
  let hostDropped = 0;
  let lastStats = { droppedPipeline: 0, droppedHost: 0 };

  const trackStats = (stats) => {
    for (const entry of stats) {
      if (entry.encoding !== 0) continue;
      // The production publisher hands the processor's stream to the worker,
      // so the worker's captured count is the capture's delivered count.
      capturedByWorker += entry.captured;
      delivered += entry.captured;
      given += entry.captured - entry.droppedQueue;
      encoded += entry.encoded;
      keyframes += entry.keyframes;
      bytes += entry.bytes;
      encodeMsTotal += entry.encodeMsTotal;
    }
  };

  const encoder = createEncodeClient({
    onBatch: (batch) => {
      batches += 1;
      trackStats(batch.stats);
      pipeline.accept(batch);
    },
    onError: (message) => {
      console.error(`screen fps probe: encoder failed: ${message}`);
    },
  });

  const pipeline = createPushPipeline(
    {
      push: async (batch) => {
        const read = readFrameBatch(batch);
        const count = read?.records.length ?? 0;
        sent += count;
        return Array.from({ length: count }, () => "accepted");
      },
      errorCode: () => "",
    },
    {
      requestKeyframe: (encoding) => encoder.requestKeyframe(encoding),
      onStale: () => undefined,
      onFailed: () => undefined,
    },
  );

  // Exactly the publisher's path: the processor's own stream goes to the
  // worker, with no page-side wrapper.
  encoder.start({
    readable: new MediaStreamTrackProcessor({ track }).readable,
    encodings: [{
      id: 0,
      choice: preset.encoder,
      size,
      fps: preset.frameRate,
      bitrateBps: bestFor === "motion" ? preset.targetBps : preset.sharpTextBps,
      scale: false,
      bestFor,
    }],
    generation: 1n,
    track: "screen",
  });

  const rows = [];
  const started = performance.now();
  let previous = {
    delivered: 0,
    given: 0,
    encoded: 0,
    sent: 0,
    batches: 0,
    keyframes: 0,
    bytes: 0,
    fixtureFrame: 0,
  };
  for (let elapsed = 1; elapsed <= seconds; elapsed += 1) {
    await delay(1_000);
    const pipelineStats = pipeline.stats();
    pipelineDropped += pipelineStats.droppedPipeline - lastStats.droppedPipeline;
    hostDropped += pipelineStats.droppedHost - lastStats.droppedHost;
    lastStats = pipelineStats;
    const fixtureFrame = fixtureFrames();
    const row = {
      second: elapsed,
      // Chromium's page visibility, which is not the whole story: a minimized
      // window can stay "visible" while it stops painting.
      visibility: document.visibilityState,
      fixtureFrame,
      fixtureDelta:
        fixtureFrame === null ? null : fixtureFrame - (previous.fixtureFrame ?? 0),
      settings: settingsOf(track),
      deliveredDelta: delivered - previous.delivered,
      givenDelta: given - previous.given,
      encodedDelta: encoded - previous.encoded,
      sentDelta: sent - previous.sent,
      batchesDelta: batches - previous.batches,
      keyframesDelta: keyframes - previous.keyframes,
      bytesDelta: bytes - previous.bytes,
      pipelineDroppedDelta: pipelineDropped,
      hostDroppedDelta: hostDropped,
      encodeMsAvg: encoded === previous.encoded ? 0 : encodeMsTotal / (encoded - previous.encoded),
      deliveredTotal: delivered,
      encodedTotal: encoded,
      sentTotal: sent,
    };
    rows.push(row);
    previous = {
      delivered,
      given,
      encoded,
      sent,
      batches,
      keyframes,
      bytes,
      fixtureFrame: fixtureFrame ?? previous.fixtureFrame,
    };
  }

  const wallMs = performance.now() - started;
  encoder.stop();
  pipeline.close();
  for (const streamTrack of captured.stream.getTracks()) streamTrack.stop();

  return {
    surface,
    bestFor,
    hostCapture: settings.capture,
    presets: capabilities.presets.map((each) => ({
      resolution: each.resolution,
      frameRate: each.frameRate,
      codec: each.encoder?.codecString ?? null,
    })),
    codec: preset.encoder.codecString,
    contentHint: track.contentHint,
    asked: { width: preset.maxWidth, height: preset.maxHeight, fps: preset.frameRate },
    encodedSize: size,
    sourceSize,
    seconds,
    wallMs,
    rows,
    totals: {
      delivered,
      capturedByWorker,
      droppedBeforeWorker: delivered - capturedByWorker,
      given,
      encoded,
      sent,
      batches,
      keyframes,
      bytes,
      pipelineDropped,
      hostDropped,
      fixtureFrames: fixtureFrames(),
      fpsDelivered: (delivered * 1_000) / wallMs,
      fpsGiven: (given * 1_000) / wallMs,
      fpsEncoded: (encoded * 1_000) / wallMs,
      fpsSent: (sent * 1_000) / wallMs,
    },
  };
}
