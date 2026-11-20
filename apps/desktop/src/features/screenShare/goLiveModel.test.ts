import { describe, expect, it } from "vitest";

import type { PresetCapability, ScreenShareCapabilities } from "./capabilityProbe";
import {
  DEFAULT_QUALITY,
  GO_LIVE_STORAGE_KEY,
  PRIVACY_DEFAULT_QUALITY,
  SHARE_SURFACES,
  bestForForFrameRate,
  canGoLive,
  deviceToStream,
  initialChoice,
  nearestQuality,
  offeredFrameRates,
  offeredPresets,
  offeredResolutions,
  offersVideoDevice,
  presetFor,
  readGoLiveChoice,
  withHostEstimates,
  withResolution,
  writeGoLiveChoice,
  type ChoiceStorage,
} from "./goLiveModel";
import type { EncoderChoice } from "./screenSharePresets";

const H264: EncoderChoice = {
  codec: "h264_annexb",
  codecString: "avc1.640028",
  hardwareAcceleration: "prefer-hardware",
};

const SIZES = {
  p720: [1_280, 720, 1_500_000, 900_000],
  p1080: [1_920, 1_080, 2_500_000, 1_500_000],
  p1440: [2_560, 1_440, 4_000_000, 2_400_000],
  source: [2_560, 1_440, 4_000_000, 2_400_000],
} as const;

/** Every preset the host lists; `encoderOf` says which of them this device can encode. */
function capabilities(
  encoderOf: (preset: PresetCapability) => EncoderChoice | null = () => H264,
): ScreenShareCapabilities {
  const presets = (Object.keys(SIZES) as Array<keyof typeof SIZES>).flatMap((resolution) =>
    ([15, 30, 60] as const).map((frameRate) => {
      const [maxWidth, maxHeight, targetBps, sharpTextBps] = SIZES[resolution];
      const preset: PresetCapability = {
        resolution,
        frameRate,
        maxWidth,
        maxHeight,
        targetBps,
        sharpTextBps,
        directViewers: 3,
        encoder: null,
      };
      return { ...preset, encoder: encoderOf(preset) };
    }),
  );
  return { canCapture: true, native: false, presets, decoders: ["h264_annexb", "vp8"], h264Level: 51, cameraPreset: null };
}

function memoryStorage(initial: Record<string, string> = {}): ChoiceStorage & {
  values: Map<string, string>;
} {
  const values = new Map(Object.entries(initial));
  return {
    values,
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => void values.set(key, value),
  };
}

describe("what the Go Live modal offers", () => {
  it("offers every preset an encoder takes, and no other", () => {
    const only1440At30OrLess = capabilities((preset) =>
      preset.resolution === "p1440" && preset.frameRate === 60 ? null : H264,
    );
    const offered = offeredPresets(only1440At30OrLess, false);
    expect(offered).toHaveLength(11);
    expect(presetFor(offered, { resolution: "p1440", frameRate: 60, bestFor: "motion" })).toBeUndefined();
    expect(presetFor(offered, { resolution: "p1440", frameRate: 30, bestFor: "motion" })).toBeDefined();
    expect(offeredFrameRates(offered, "p1440")).toEqual([15, 30]);
    expect(offeredFrameRates(offered, "p720")).toEqual([15, 30, 60]);
  });

  it("lists the resolutions that keep at least one frame rate, smallest first", () => {
    const offered = offeredPresets(
      capabilities((preset) => (preset.resolution === "p1080" ? null : H264)),
      false,
    );
    expect(offeredResolutions(offered)).toEqual(["p720", "p1440", "source"]);
    expect(offeredResolutions([])).toEqual([]);
  });

  it("limits privacy mode to 720p and 1080p at 30 fps at most", () => {
    const offered = offeredPresets(capabilities(), true);
    expect(offeredResolutions(offered)).toEqual(["p720", "p1080"]);
    expect(offeredFrameRates(offered, "p720")).toEqual([15, 30]);
    expect(offeredFrameRates(offered, "p1080")).toEqual([15, 30]);
    expect(offered).toHaveLength(4);
  });

  it("offers nothing where no encoder takes any preset", () => {
    expect(offeredPresets(capabilities(() => null), false)).toEqual([]);
  });
});

describe("the host's estimate", () => {
  it("replaces the probe's count of direct viewers with the host's fresh one", () => {
    const merged = withHostEstimates(capabilities(), {
      presets: [
        {
          resolution: "p1080",
          frameRate: 30,
          maxWidth: 1_920,
          maxHeight: 1_080,
          targetBps: 2_500_000,
          sharpTextBps: 1_500_000,
          directViewers: 1,
        },
      ],
    });
    expect(presetFor(merged.presets, DEFAULT_QUALITY)?.directViewers).toBe(1);
    // A preset the host does not list keeps what the probe found.
    expect(presetFor(merged.presets, { resolution: "p720", frameRate: 15, bestFor: "motion" })?.directViewers).toBe(3);
    expect(merged.presets).toHaveLength(12);
  });
});

describe("the nearest quality", () => {
  const all = offeredPresets(capabilities(), false);

  it("is the quality itself where it is offered", () => {
    expect(nearestQuality(all, { resolution: "p1440", frameRate: 60, bestFor: "motion" })).toEqual({
      resolution: "p1440",
      frameRate: 60,
      bestFor: "motion",
    });
  });

  it("keeps the resolution and moves the frame rate when the frame rate is missing", () => {
    const noSixty = offeredPresets(
      capabilities((preset) => (preset.frameRate === 60 ? null : H264)),
      false,
    );
    expect(nearestQuality(noSixty, { resolution: "p1440", frameRate: 60, bestFor: "motion" })).toEqual({
      resolution: "p1440",
      frameRate: 30,
      bestFor: "motion",
    });
  });

  it("moves to the nearest resolution when the resolution is missing, the smaller on a tie", () => {
    const noP1080 = offeredPresets(
      capabilities((preset) => (preset.resolution === "p1080" ? null : H264)),
      false,
    );
    // 1080p sits between 720p and 1440p: the smaller wins the tie.
    expect(nearestQuality(noP1080, DEFAULT_QUALITY)).toEqual({ resolution: "p720", frameRate: 30, bestFor: "motion" });
    expect(nearestQuality(all, { resolution: "source", frameRate: 15, bestFor: "motion" })).toEqual({
      resolution: "source",
      frameRate: 15,
      bestFor: "motion",
    });
  });

  it("has no answer where nothing is offered", () => {
    expect(nearestQuality([], DEFAULT_QUALITY)).toBeNull();
  });

  it("keeps the frame rate on a new resolution as far as that resolution offers it", () => {
    const offered = offeredPresets(
      capabilities((preset) =>
        preset.resolution === "p1440" && preset.frameRate === 60 ? null : H264,
      ),
      false,
    );
    expect(withResolution(offered, { resolution: "p720", frameRate: 60, bestFor: "motion" }, "p1440")).toEqual({
      resolution: "p1440",
      frameRate: 30,
      bestFor: "motion",
    });
    expect(withResolution(offered, { resolution: "p720", frameRate: 15, bestFor: "motion" }, "p1080")).toEqual({
      resolution: "p1080",
      frameRate: 15,
      bestFor: "motion",
    });
    // A resolution nothing offers changes nothing.
    expect(withResolution([], { resolution: "p720", frameRate: 15, bestFor: "motion" }, "p1080")).toEqual({
      resolution: "p720",
      frameRate: 15,
      bestFor: "motion",
    });
  });
});

describe("what the modal starts with", () => {
  it("starts at 1080p30 on a screen when nothing was chosen before", () => {
    const offered = offeredPresets(capabilities(), false);
    expect(initialChoice(null, offered, false)).toEqual({
      surface: "monitor",
      deviceId: null,
      quality: DEFAULT_QUALITY,
      bestFor: "motion",
      sound: true,
    });
  });

  it("starts at 720p30 in privacy mode", () => {
    const offered = offeredPresets(capabilities(), true);
    expect(initialChoice(null, offered, true).quality).toEqual(PRIVACY_DEFAULT_QUALITY);
  });

  it("starts from the last choice", () => {
    const offered = offeredPresets(capabilities(), false);
    const saved = {
      surface: "window" as const,
      deviceId: null,
      quality: { resolution: "p1440", frameRate: 60, bestFor: "motion" } as const,
      bestFor: "motion" as const,
      sound: false,
    };
    expect(initialChoice(saved, offered, false)).toEqual(saved);
  });

  it("brings the last choice down to what is offered now", () => {
    const privacy = offeredPresets(capabilities(), true);
    const saved = {
      surface: "window" as const,
      deviceId: null,
      quality: { resolution: "p1440", frameRate: 60, bestFor: "motion" } as const,
      bestFor: "motion" as const,
      sound: true,
    };
    // 1440p60 is not offered in privacy mode: 1080p30 is the nearest that is.
    expect(initialChoice(saved, privacy, true)).toEqual({
      surface: "window",
      deviceId: null,
      quality: { resolution: "p1080", frameRate: 30, bestFor: "motion" },
      bestFor: "motion",
      sound: true,
    });
    expect(initialChoice(saved, [], false)).toEqual({
      surface: "window",
      deviceId: null,
      quality: null,
      bestFor: "motion",
      sound: true,
    });
  });
});

describe("Best for", () => {
  it("defaults to Smooth motion at 60 fps and Sharp text at 15", () => {
    expect(bestForForFrameRate(60, null)).toBe("motion");
    expect(bestForForFrameRate(15, null)).toBe("text");
  });

  it("keeps the last choice at 30 fps, Smooth motion the first time", () => {
    expect(bestForForFrameRate(30, null)).toBe("motion");
    expect(bestForForFrameRate(30, "text")).toBe("text");
    expect(bestForForFrameRate(30, "motion")).toBe("motion");
  });
});

describe("the last choice, kept per device", () => {
  it("writes the choice and reads it back", () => {
    const storage = memoryStorage();
    writeGoLiveChoice(storage, {
      surface: "window",
      deviceId: null,
      quality: { resolution: "p720", frameRate: 15, bestFor: "text" },
      bestFor: "text",
      sound: false,
    });
    expect(JSON.parse(storage.values.get(GO_LIVE_STORAGE_KEY) ?? "null")).toEqual({
      surface: "window",
      deviceId: null,
      resolution: "p720",
      frameRate: 15,
      bestFor: "text",
      sound: false,
    });
    expect(readGoLiveChoice(storage)).toEqual({
      surface: "window",
      deviceId: null,
      quality: { resolution: "p720", frameRate: 15, bestFor: "text" },
      bestFor: "text",
      sound: false,
    });
  });

  it("keeps sound on for a choice kept without a word on it", () => {
    const kept = JSON.stringify({
      surface: "monitor",
      resolution: "p720",
      frameRate: 30,
      bestFor: "motion",
    });
    expect(readGoLiveChoice(memoryStorage({ [GO_LIVE_STORAGE_KEY]: kept }))?.sound).toBe(true);
    const odd = JSON.stringify({
      surface: "monitor",
      resolution: "p720",
      frameRate: 30,
      bestFor: "motion",
      sound: 1,
    });
    expect(readGoLiveChoice(memoryStorage({ [GO_LIVE_STORAGE_KEY]: odd }))?.sound).toBe(true);
  });

  it("reads nothing where nothing is kept, or what is kept is not a choice", () => {
    expect(readGoLiveChoice(null)).toBeNull();
    expect(readGoLiveChoice(memoryStorage())).toBeNull();
    const bad = (value: string) =>
      readGoLiveChoice(memoryStorage({ [GO_LIVE_STORAGE_KEY]: value }));
    expect(bad("not json")).toBeNull();
    expect(bad("null")).toBeNull();
    expect(bad(JSON.stringify({ surface: "tv", resolution: "p720", frameRate: 15 }))).toBeNull();
    expect(bad(JSON.stringify({ surface: "window", resolution: "8k", frameRate: 15 }))).toBeNull();
    const oddRate = JSON.stringify({ surface: "window", resolution: "p720", frameRate: 24 });
    expect(bad(oddRate)).toBeNull();
    expect(bad(JSON.stringify({ surface: "window", resolution: "p720" }))).toBeNull();
    // A stored choice without a valid bestFor is invalid: no reading of the old shape.
    expect(
      bad(JSON.stringify({ surface: "window", resolution: "p720", frameRate: 15 })),
    ).toBeNull();
    expect(
      bad(
        JSON.stringify({
          surface: "window",
          resolution: "p720",
          frameRate: 15,
          bestFor: "sharp",
        }),
      ),
    ).toBeNull();
  });

  it("does not mind a storage that refuses", () => {
    const refusing: ChoiceStorage = {
      getItem: () => {
        throw new Error("blocked");
      },
      setItem: () => {
        throw new Error("blocked");
      },
    };
    expect(readGoLiveChoice(refusing)).toBeNull();
    expect(() =>
      writeGoLiveChoice(refusing, {
        surface: "monitor",
        deviceId: null,
        quality: DEFAULT_QUALITY,
        bestFor: "motion",
        sound: true,
      }),
    ).not.toThrow();
    expect(() =>
      writeGoLiveChoice(null, {
        surface: "monitor",
        deviceId: null,
        quality: DEFAULT_QUALITY,
        bestFor: "motion",
        sound: true,
      }),
    ).not.toThrow();
  });
});

describe("a video device", () => {
  it("is offered at the page encoder's presets, apart from the screen's", () => {
    const caps = capabilities();
    const device = { ...caps, devicePresets: caps.presets.filter((each) => each.frameRate === 30) };
    expect(offersVideoDevice(caps)).toBe(false);
    expect(offersVideoDevice(device)).toBe(true);
    expect(offeredPresets(device, false, "device").every((each) => each.frameRate === 30)).toBe(true);
    expect(offeredPresets(device, false, "monitor")).toEqual(offeredPresets(caps, false));
    expect(offeredPresets(caps, false, "device")).toEqual([]);
  });

  it("carries the host's estimate into the device presets too", () => {
    const caps = capabilities();
    const device = { ...caps, devicePresets: caps.presets };
    const estimated = withHostEstimates(device, {
      presets: caps.presets.map((preset) => ({ ...preset, directViewers: 9 })),
    });
    expect(estimated.devicePresets?.every((each) => each.directViewers === 9)).toBe(true);
  });

  it("shows the device last streamed while listed, else the call's camera, else the first", () => {
    const listed = [{ deviceId: "webcam" }, { deviceId: "obs" }];
    expect(deviceToStream(listed, "obs", "webcam")).toBe("obs");
    expect(deviceToStream(listed, "gone", "obs")).toBe("obs");
    expect(deviceToStream(listed, "gone", "gone-too")).toBe("webcam");
    expect(deviceToStream([], "obs", null)).toBeNull();
  });

  it("keeps the device with the last choice", () => {
    const storage = memoryStorage();
    writeGoLiveChoice(storage, {
      surface: "device",
      deviceId: "obs",
      quality: DEFAULT_QUALITY,
      bestFor: "motion",
      sound: true,
    });
    expect(readGoLiveChoice(storage)).toMatchObject({ surface: "device", deviceId: "obs" });
    expect(SHARE_SURFACES).toContain("device");
  });

  it("lets a device go live that streams a video device but captures no screen (Linux)", () => {
    const caps = capabilities();
    expect(canGoLive(caps)).toBe(true);
    const linux = { ...caps, canCapture: false, devicePresets: caps.presets };
    expect(canGoLive(linux)).toBe(true);
    expect(canGoLive({ ...linux, devicePresets: [] })).toBe(false);
  });
});
