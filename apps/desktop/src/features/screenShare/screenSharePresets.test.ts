import { describe, expect, it } from "vitest";

import {
  avcCodecString,
  avcLevelIdc,
  cameraSizeForFrame,
  contentHintFor,
  decoderConfig,
  encoderConfig,
  fitSize,
  type EncoderChoice,
} from "./screenSharePresets";

describe("fitSize", () => {
  const cap1080 = { width: 1_920, height: 1_080 };

  it.each([
    [
      "a source that fits",
      { width: 1_920, height: 1_080 },
      cap1080,
      { width: 1_920, height: 1_080 },
    ],
    ["4K into 1080p", { width: 3_840, height: 2_160 }, cap1080, { width: 1_920, height: 1_080 }],
    [
      "1440p into 720p",
      { width: 2_560, height: 1_440 },
      { width: 1_280, height: 720 },
      { width: 1_280, height: 720 },
    ],
    [
      "a laptop screen, never upscaled",
      { width: 1_366, height: 768 },
      cap1080,
      { width: 1_366, height: 768 },
    ],
    ["odd sides made even", { width: 1_367, height: 769 }, cap1080, { width: 1_366, height: 768 }],
    [
      "an ultrawide, keeping its aspect",
      { width: 3_440, height: 1_440 },
      { width: 2_560, height: 1_440 },
      { width: 2_560, height: 1_072 },
    ],
    ["a portrait window", { width: 1_080, height: 1_920 }, cap1080, { width: 608, height: 1_080 }],
    [
      "a window smaller than the cap",
      { width: 800, height: 600 },
      cap1080,
      { width: 800, height: 600 },
    ],
    ["a sliver", { width: 1, height: 1 }, cap1080, { width: 2, height: 2 }],
  ])("%s", (_label, source, cap, expected) => {
    expect(fitSize(source, cap)).toEqual(expected);
  });

  it("never returns a side past the cap", () => {
    for (const width of [1_919, 1_921, 2_047, 4_097]) {
      const fitted = fitSize({ width, height: 1_079 }, cap1080);
      expect(fitted.width).toBeLessThanOrEqual(cap1080.width);
      expect(fitted.height).toBeLessThanOrEqual(cap1080.height);
      expect(fitted.width % 2).toBe(0);
      expect(fitted.height % 2).toBe(0);
    }
  });
});

describe("cameraSizeForFrame", () => {
  it("turns the cap to the frame's orientation, keeping even sides and its pixel budget", () => {
    expect(cameraSizeForFrame({ width: 360, height: 640 }, { width: 640, height: 360 }))
      .toEqual({ width: 360, height: 640 });
    expect(cameraSizeForFrame({ width: 640, height: 360 }, { width: 360, height: 640 }))
      .toEqual({ width: 640, height: 360 });
    expect(cameraSizeForFrame({ width: 360, height: 640 }, { width: 320, height: 180 }))
      .toEqual({ width: 180, height: 320 });
    const large = cameraSizeForFrame({ width: 1_080, height: 1_920 }, { width: 1_280, height: 720 });
    expect(large).toEqual({ width: 720, height: 1_280 });
    expect(large.width % 2 + large.height % 2).toBe(0);
  });
});

describe("contentHintFor", () => {
  it("follows the Best for choice", () => {
    expect(contentHintFor("motion")).toBe("motion");
    expect(contentHintFor("text")).toBe("detail");
  });
});

describe("H.264 levels", () => {
  it.each([
    [{ width: 1_280, height: 720 }, 15, 31],
    [{ width: 1_280, height: 720 }, 30, 31],
    [{ width: 1_280, height: 720 }, 60, 32],
    [{ width: 1_920, height: 1_080 }, 15, 40],
    [{ width: 1_920, height: 1_080 }, 30, 40],
    [{ width: 1_920, height: 1_080 }, 60, 42],
    [{ width: 2_560, height: 1_440 }, 15, 50],
    [{ width: 2_560, height: 1_440 }, 30, 50],
    [{ width: 2_560, height: 1_440 }, 60, 51],
    [{ width: 4_096, height: 2_160 }, 60, 52],
  ])("carries %j at %i fps with level_idc %i", (size, fps, idc) => {
    expect(avcLevelIdc(size, fps)).toBe(idc);
  });

  it("has no level for a size past them all", () => {
    expect(avcLevelIdc({ width: 8_192, height: 4_320 }, 60)).toBeNull();
    expect(avcCodecString("high", { width: 8_192, height: 4_320 }, 60)).toBeNull();
  });

  it("writes the codec string of each profile at the level the size needs", () => {
    const size = { width: 1_920, height: 1_080 };
    expect(avcCodecString("high", size, 30)).toBe("avc1.640028");
    expect(avcCodecString("main", size, 60)).toBe("avc1.4d002a");
    expect(avcCodecString("constrained_baseline", { width: 1_280, height: 720 }, 30)).toBe(
      "avc1.42e01f",
    );
    expect(avcCodecString("high", { width: 2_560, height: 1_440 }, 60)).toBe("avc1.640033");
  });
});

describe("the codec configurations", () => {
  const h264: EncoderChoice = {
    codec: "h264_annexb",
    codecString: "avc1.640028",
    hardwareAcceleration: "prefer-hardware",
  };
  const vp8: EncoderChoice = {
    codec: "vp8",
    codecString: "vp8",
    hardwareAcceleration: "no-preference",
  };
  const size = { width: 1_920, height: 1_080 };

  it("encodes H.264 in real time, at a variable bitrate, as Annex B", () => {
    expect(encoderConfig(h264, size, 30, 2_500_000)).toEqual({
      codec: "avc1.640028",
      width: 1_920,
      height: 1_080,
      framerate: 30,
      bitrate: 2_500_000,
      bitrateMode: "variable",
      latencyMode: "realtime",
      hardwareAcceleration: "prefer-hardware",
      avc: { format: "annexb" },
    });
  });

  it("takes the bitrate mode from Best for: constant for motion, variable for text", () => {
    expect(encoderConfig(h264, size, 30, 2_500_000, "motion").bitrateMode).toBe("constant");
    expect(encoderConfig(h264, size, 30, 2_500_000, "text").bitrateMode).toBe("variable");
  });

  it("gives VP8 no H.264 options", () => {
    const config = encoderConfig(vp8, size, 15, 900_000);
    expect(config).toEqual({
      codec: "vp8",
      width: 1_920,
      height: 1_080,
      framerate: 15,
      bitrate: 900_000,
      bitrateMode: "variable",
      latencyMode: "realtime",
      hardwareAcceleration: "no-preference",
    });
    expect("avc" in config).toBe(false);
  });

  it("decodes for latency: H.264 as High at the stream's level, VP8 as it is", () => {
    expect(decoderConfig("h264_annexb", size, 30)).toEqual({
      codec: "avc1.640028",
      optimizeForLatency: true,
    });
    expect(decoderConfig("h264_annexb", { width: 2_560, height: 1_440 }, 60)).toEqual({
      codec: "avc1.640033",
      optimizeForLatency: true,
    });
    expect(decoderConfig("vp8", size, 30)).toEqual({ codec: "vp8", optimizeForLatency: true });
    expect(decoderConfig("h264_annexb", { width: 9_000, height: 9_000 }, 60)).toBeNull();
  });
});
