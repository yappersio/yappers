import { describe, expect, it, vi } from "vitest";

import {
  dualEncoderSupport,
  probeDualEncoders,
  resetDualEncoderProbe,
  type DualEncoderPlan,
  type DualEncoderScope,
} from "./dualEncoderProbe";
import type { EncoderChoice } from "./screenSharePresets";

const CHOICE: EncoderChoice = {
  codec: "h264_annexb",
  codecString: "avc1.64001f",
  hardwareAcceleration: "prefer-hardware",
};

const MAIN: DualEncoderPlan = {
  choice: CHOICE,
  size: { width: 1_280, height: 720 },
  fps: 30,
  bitrateBps: 2_500_000,
};

const LOW: DualEncoderPlan = {
  choice: { ...CHOICE, codecString: "avc1.64001e", hardwareAcceleration: "prefer-software" },
  size: { width: 320, height: 180 },
  fps: 15,
  bitrateBps: 150_000,
};

class FakeFrame {
  closed = false;
  constructor(readonly init: VideoFrameBufferInit) {}
  close() {
    this.closed = true;
  }
}

class FakeEncoder {
  static instances: FakeEncoder[] = [];
  static outputs = 2;
  state: "unconfigured" | "configured" | "closed" = "unconfigured";
  configs: VideoEncoderConfig[] = [];
  constructor(readonly init: VideoEncoderInit) {
    FakeEncoder.instances.push(this);
  }
  configure(config: VideoEncoderConfig) {
    this.configs.push(config);
    this.state = "configured";
  }
  encode(frame: FakeFrame) {
    if (FakeEncoder.outputs-- > 0) {
      this.init.output(
        { type: "key", timestamp: 0, byteLength: 1, copyTo: () => undefined } as unknown as EncodedVideoChunk,
        {},
      );
    }
    frame.close();
  }
  close() {
    this.state = "closed";
  }
}

function scope(): DualEncoderScope & { frames: FakeFrame[] } {
  FakeEncoder.instances = [];
  FakeEncoder.outputs = 2;
  const frames: FakeFrame[] = [];
  return {
    VideoEncoder: FakeEncoder as unknown as DualEncoderScope["VideoEncoder"],
    VideoFrame: class extends FakeFrame {
      constructor(_data: BufferSource, init: VideoFrameBufferInit) {
        super(init);
        frames.push(this);
      }
    } as unknown as DualEncoderScope["VideoFrame"],
    setTimeout: (callback) => globalThis.setTimeout(callback, 0) as unknown as number,
    clearTimeout: (timer) => globalThis.clearTimeout(timer),
    frames,
  };
}

describe("the dual-encoder probe", () => {
  it("configures both plans for real and answers yes when both produce a frame", async () => {
    const env = scope();
    await expect(probeDualEncoders(MAIN, LOW, env)).resolves.toBe(true);
    expect(FakeEncoder.instances).toHaveLength(2);
    expect(FakeEncoder.instances[0]?.configs[0]).toMatchObject({
      width: 1_280,
      height: 720,
      hardwareAcceleration: "prefer-hardware",
    });
    expect(FakeEncoder.instances[1]?.configs[0]).toMatchObject({
      width: 320,
      height: 180,
      hardwareAcceleration: "prefer-software",
    });
    expect(FakeEncoder.instances.every((encoder) => encoder.state === "closed")).toBe(true);
    expect(env.frames.every((frame) => frame.closed)).toBe(true);
  });

  it("answers no when an encoder refuses its configuration", async () => {
    const env = scope();
    FakeEncoder.instances = [];
    const refusing = class extends FakeEncoder {
      configure() {
        throw new Error("no second session");
      }
    };
    const refusingScope = {
      ...env,
      VideoEncoder: refusing as unknown as DualEncoderScope["VideoEncoder"],
    };
    await expect(probeDualEncoders(MAIN, LOW, refusingScope)).resolves.toBe(false);
  });

  it("answers no when one encoder never produces a frame", async () => {
    vi.useFakeTimers();
    try {
      const env = scope();
      FakeEncoder.outputs = 1;
      const answer = probeDualEncoders(MAIN, LOW, env, 500);
      await vi.advanceTimersByTimeAsync(500);
      await expect(answer).resolves.toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("remembers the session's answer and forgets it only when reset", async () => {
    resetDualEncoderProbe();
    // No WebCodecs in this Node test: the first answer is a "no", kept for the session.
    expect(await dualEncoderSupport(MAIN, LOW)).toBe(false);
    vi.stubGlobal("VideoEncoder", class {});
    vi.stubGlobal("VideoFrame", class {});
    expect(await dualEncoderSupport(MAIN, LOW)).toBe(false);
    resetDualEncoderProbe();
    vi.unstubAllGlobals();
  });
});
