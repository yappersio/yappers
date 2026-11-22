import { describe, expect, it } from "vitest";

import type { EncodeEncodingStats } from "./encodeRuntime";
import {
  addPublishStats,
  createPublishStatsWindow,
  nativePublishStats,
  publishStatsOf,
} from "./publishStats";

function encoded(encoding: number, change: Partial<EncodeEncodingStats> = {}): EncodeEncodingStats {
  return {
    encoding,
    captured: 30,
    encoded: 30,
    droppedQueue: 0,
    repeated: 0,
    encodeMsTotal: 60,
    keyframes: 1,
    bytes: 300_000,
    ...change,
  };
}

describe("the 10 s publish numbers", () => {
  it("measures capture, encode, bitrate, keyframes and bits per pixel", () => {
    const window = createPublishStatsWindow(0);
    addPublishStats(window, [encoded(0)], { droppedPipeline: 0, droppedHost: 0, sent: {} });
    const { stats } = publishStatsOf(window, 10_000, "screen", [
      { id: 0, size: { width: 1_920, height: 1_080 }, fps: 30 },
    ], { width: 1_920, height: 1_080 });
    expect(stats[0]).toMatchObject({
      track: "screen",
      encoding: 0,
      captureFps: 3,
      encodeFps: 3,
      encodeMs: 2,
      bitrateBps: 240_000,
      keyframes: 1,
      droppedEncoderQueue: 0,
      droppedPipeline: 0,
      droppedHost: 0,
      delivered: { width: 1_920, height: 1_080 },
      asked: { width: 1_920, height: 1_080 },
    });
    expect(stats[0]?.bitsPerPixel).toBeCloseTo(240_000 / (1_920 * 1_080 * 30), 10);
  });

  it("keeps a camera's two encodings apart", () => {
    const window = createPublishStatsWindow(0);
    addPublishStats(window, [encoded(0), encoded(1, { encoded: 15, bytes: 30_000 })], {
      droppedPipeline: 0,
      droppedHost: 0,
      sent: {},
    });
    const { stats } = publishStatsOf(window, 10_000, "camera", [
      { id: 0, size: { width: 1_280, height: 720 }, fps: 30 },
      { id: 1, size: { width: 320, height: 180 }, fps: 15 },
    ], null);
    expect(stats.map(({ encoding }) => encoding)).toEqual([0, 1]);
    expect(stats[0]?.bitrateBps).toBe(240_000);
    expect(stats[1]?.bitrateBps).toBe(24_000);
    expect(stats[1]?.delivered).toBeNull();
  });

  it("splits dropped frames by cause and counts only each window's new drops", () => {
    const window = createPublishStatsWindow(0);
    addPublishStats(window, [encoded(0, { droppedQueue: 2 })], {
      droppedPipeline: 1,
      droppedHost: 3,
      sent: {},
    });
    addPublishStats(window, [encoded(0, { droppedQueue: 1 })], {
      droppedPipeline: 4,
      droppedHost: 3,
      sent: {},
    });
    const { stats, next } = publishStatsOf(window, 5_000, "screen", [
      { id: 0, size: { width: 1_920, height: 1_080 }, fps: 30 },
    ], null);
    expect(stats[0]).toMatchObject({
      droppedEncoderQueue: 3,
      droppedPipeline: 4,
      droppedHost: 3,
    });
    expect(next.droppedPipeline).toBe(0);
    expect(next.droppedHost).toBe(0);
  });

  it("counts captured, encoded, repeated and sent frames a second per encoding", () => {
    const window = createPublishStatsWindow(0);
    addPublishStats(window, [encoded(0, { captured: 200, encoded: 600, repeated: 400 })], {
      droppedPipeline: 0,
      droppedHost: 0,
      sent: { 0: 100 },
    });
    addPublishStats(window, [], { droppedPipeline: 0, droppedHost: 0, sent: { 0: 590 } });
    const first = publishStatsOf(window, 10_000, "screen", [
      { id: 0, size: { width: 1_920, height: 1_080 }, fps: 60 },
    ], null);
    expect(first.stats[0]).toMatchObject({ captureFps: 20, encodeFps: 60, repeatedFps: 40, sentFps: 59 });
    // The pipeline's totals carry on: the next window counts only what it sent itself.
    addPublishStats(first.next, [], { droppedPipeline: 2, droppedHost: 0, sent: { 0: 600 } });
    addPublishStats(first.next, [], { droppedPipeline: 2, droppedHost: 0, sent: { 0: 610 } });
    const second = publishStatsOf(first.next, 20_000, "screen", [
      { id: 0, size: { width: 1_920, height: 1_080 }, fps: 60 },
    ], null);
    expect(second.stats[0]).toMatchObject({ sentFps: 2, droppedPipeline: 2 });
  });

  it("turns a native capture's counts into frames a second on its path", () => {
    const stats = nativePublishStats(
      {
        windowMs: 10_000,
        captured: 300,
        encoded: 600,
        repeated: 300,
        sent: 590,
        way: "crop",
        encoder: "hardware",
      },
      { width: 1_920, height: 1_080 },
    );
    expect(stats).toMatchObject({
      path: { kind: "native", way: "crop", encoder: "hardware" },
      captureFps: 30,
      encodeFps: 60,
      repeatedFps: 30,
      sentFps: 59,
      droppedHost: 10,
    });
  });

  it("starts a fresh window each time", () => {
    const window = createPublishStatsWindow(0);
    addPublishStats(window, [encoded(0)], { droppedPipeline: 0, droppedHost: 0, sent: {} });
    const { next } = publishStatsOf(window, 10_000, "screen", [], null);
    expect(next.startedAt).toBe(10_000);
    expect(next.encodings.size).toBe(0);
  });
});
