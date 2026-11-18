// The publisher's 10 s numbers (M5; design 4.13, MD-14): per live track, what the capture
// delivered against what was asked, what the encoders made of it, and where frames were lost.
// Pure arithmetic, so the publisher's timer and the tests share it.
//
//   - The capture's rate is the highest `captured` count among the encodings: `low` skips frames
//     but the capture still offered them.
//   - Encode time is the summed time from `encode` to its output over the frames encoded.
//   - Bits per pixel is the measured bitrate over the pixels a second the encoding aims at.
//   - Dropped frames are split by cause: the encoder's queue, the page's push pipeline, and the
//     share turning a frame back (the host).

import type { MediaTrack } from "../../bridge/screenShareBridge";
import type { EncodeEncodingStats } from "./encodeRuntime";
import type { Size } from "./screenSharePresets";
import type { PushPipelineStats } from "./pushPipeline";

/** One encoding's numbers for the last window. */
export interface PublishStats {
  track: MediaTrack;
  encoding: number;
  captureFps: number;
  /** What the capture reports now; `null` when it says nothing. */
  delivered: Size | null;
  asked: Size;
  encodeFps: number;
  encodeMs: number;
  bitrateBps: number;
  keyframes: number;
  droppedEncoderQueue: number;
  droppedPipeline: number;
  droppedHost: number;
  /** Measured bitrate over the encoding's pixels a second. */
  bitsPerPixel: number;
}

interface EncodingWindow {
  captured: number;
  encoded: number;
  encodeMsTotal: number;
  bytes: number;
  keyframes: number;
  droppedEncoderQueue: number;
}

export interface PublishStatsWindow {
  startedAt: number;
  encodings: Map<number, EncodingWindow>;
  droppedPipeline: number;
  droppedHost: number;
  /** The pipeline's cumulative counters as last read. */
  seenPipeline: number;
  seenHost: number;
}

export function createPublishStatsWindow(now: number): PublishStatsWindow {
  return {
    startedAt: now,
    encodings: new Map(),
    droppedPipeline: 0,
    droppedHost: 0,
    seenPipeline: 0,
    seenHost: 0,
  };
}

/** Adds one posted batch's counters and the pipeline's new drops to the window. */
export function addPublishStats(
  window: PublishStatsWindow,
  stats: readonly EncodeEncodingStats[],
  pipeline: PushPipelineStats,
): void {
  for (const encoding of stats) {
    const entry = window.encodings.get(encoding.encoding) ?? {
      captured: 0,
      encoded: 0,
      encodeMsTotal: 0,
      bytes: 0,
      keyframes: 0,
      droppedEncoderQueue: 0,
    };
    entry.captured += encoding.captured;
    entry.encoded += encoding.encoded;
    entry.encodeMsTotal += encoding.encodeMsTotal;
    entry.bytes += encoding.bytes;
    entry.keyframes += encoding.keyframes;
    entry.droppedEncoderQueue += encoding.droppedQueue;
    window.encodings.set(encoding.encoding, entry);
  }
  window.droppedPipeline += Math.max(0, pipeline.droppedPipeline - window.seenPipeline);
  window.droppedHost += Math.max(0, pipeline.droppedHost - window.seenHost);
  window.seenPipeline = pipeline.droppedPipeline;
  window.seenHost = pipeline.droppedHost;
}

/** The planning shape `publishStatsOf` needs of each encoding. */
export interface EncodingPlanLike {
  id: number;
  size: Size;
  fps: number;
}

/**
 * The window's numbers for every encoding, and a fresh window from `now`. The window's own
 * counters are the deltas since it was last read.
 */
export function publishStatsOf(
  window: PublishStatsWindow,
  now: number,
  track: MediaTrack,
  plans: readonly EncodingPlanLike[],
  delivered: Size | null,
): { stats: PublishStats[]; next: PublishStatsWindow } {
  const seconds = Math.max(0.001, (now - window.startedAt) / 1_000);
  const captured = Math.max(0, ...plans.map((plan) => window.encodings.get(plan.id)?.captured ?? 0));
  const stats = plans.map((plan) => {
    const entry = window.encodings.get(plan.id);
    const encoded = entry?.encoded ?? 0;
    const bitrateBps = entry === undefined ? 0 : Math.round((entry.bytes * 8) / seconds);
    return {
      track,
      encoding: plan.id,
      captureFps: captured / seconds,
      delivered,
      asked: plan.size,
      encodeFps: encoded / seconds,
      encodeMs: encoded === 0 ? 0 : (entry?.encodeMsTotal ?? 0) / encoded,
      bitrateBps,
      keyframes: entry?.keyframes ?? 0,
      droppedEncoderQueue: entry?.droppedEncoderQueue ?? 0,
      droppedPipeline: window.droppedPipeline,
      droppedHost: window.droppedHost,
      bitsPerPixel:
        plan.size.width * plan.size.height * plan.fps === 0
          ? 0
          : bitrateBps / (plan.size.width * plan.size.height * plan.fps),
    };
  });
  return { stats, next: createPublishStatsWindow(now) };
}
