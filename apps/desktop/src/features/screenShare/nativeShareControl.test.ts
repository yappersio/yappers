import { describe, expect, it, vi } from "vitest";

import type { NativeShareHandle } from "../../bridge/screenShareBridge";

import type { ScreenShareCapabilities } from "./capabilityProbe";
import { createNativeShareController } from "./nativeShareController";

const calls = vi.hoisted(() => ({ log: [] as string[] }));

vi.mock("./shareControl", () => ({
  screenShareControl: {
    handlers: () => {
      calls.log.push("prepare");
      return {};
    },
    retarget: () => {
      calls.log.push("retarget");
    },
    end: () => {
      calls.log.push("end");
    },
  },
}));

function capabilities(): ScreenShareCapabilities {
  const presets = (["p720", "p1080"] as const).flatMap((resolution) =>
    ([15, 30] as const).map((frameRate) => ({
      resolution,
      frameRate,
      maxWidth: 1_920,
      maxHeight: 1_080,
      targetBps: 2_500_000,
      sharpTextBps: 1_500_000,
      directViewers: 3,
      encoder: {
        codec: "h264_annexb" as const,
        codecString: "avc1.640028",
        hardwareAcceleration: "prefer-hardware" as const,
      },
    })),
  );
  return { canCapture: true, native: true, presets, decoders: ["h264_annexb"], h264Level: 51, cameraPreset: null };
}

describe("a native monitor share's remote control", () => {
  it("maps control to the monitor once the capture runs, not only before it starts", async () => {
    calls.log.length = 0;
    const handle: NativeShareHandle = {
      generation: "7",
      changeSource: async () => undefined,
      update: async () => undefined,
      stop: async () => undefined,
    };
    const controller = createNativeShareController({
      start: async () => {
        // Rust learns the captured monitor only while this call runs.
        calls.log.push("started");
        return handle;
      },
      cancelPick: async () => undefined,
      pickSource: async () => null,
      closePickSource: () => undefined,
      errorCode: () => "unknown",
    });
    expect(
      await controller.start({
        surface: "monitor",
        quality: { resolution: "p1080", frameRate: 30, bestFor: "motion" },
        capabilities: capabilities(),
        soundAvailable: false,
        sound: false,
      }),
    ).toEqual({ ok: true });
    expect(calls.log.indexOf("retarget")).toBeGreaterThan(calls.log.indexOf("started"));
  });
});
