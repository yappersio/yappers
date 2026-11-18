// The first-start answer to "can this device really run two camera encoders?" (M5, design 4.6):
// `isConfigSupported` proves a config alone, not two sessions. The probe configures the main and
// the low encoder for real and encodes one frame with each; only both outputs within the timeout
// mean the device publishes `low`. The answer is kept for the session.
//
// `low` asks for software (`prefer-software`, MD-10), so a GPU that limits hardware sessions is
// not the question here; the question is whether two encoder sessions run at all.

import { encoderConfig, type EncoderChoice, type Size } from "./screenSharePresets";

export interface DualEncoderScope {
  VideoEncoder: new (init: VideoEncoderInit) => VideoEncoder;
  VideoFrame: new (data: BufferSource, init: VideoFrameBufferInit) => VideoFrame;
  setTimeout(callback: () => void, ms: number): number;
  clearTimeout(timer: number): void;
}

export interface DualEncoderPlan {
  choice: EncoderChoice;
  size: Size;
  fps: number;
  bitrateBps: number;
}

/** How long both encoders have to produce one frame. */
export const DUAL_ENCODER_TIMEOUT_MS = 1_000;

/** A black RGBA frame of `size`, the probe's input. */
function probeFrame(
  scope: DualEncoderScope,
  size: Size,
  timestamp: number,
): VideoFrame | null {
  try {
    return new scope.VideoFrame(new Uint8Array(size.width * size.height * 4), {
      format: "RGBA",
      codedWidth: size.width,
      codedHeight: size.height,
      timestamp,
    });
  } catch {
    return null;
  }
}

/** Whether both plans produce one frame each within the timeout. */
export function probeDualEncoders(
  main: DualEncoderPlan,
  low: DualEncoderPlan,
  scope: DualEncoderScope,
  timeoutMs = DUAL_ENCODER_TIMEOUT_MS,
): Promise<boolean> {
  return new Promise((resolve) => {
    const encoders: VideoEncoder[] = [];
    const frames: VideoFrame[] = [];
    let answered = false;
    let outputs = 0;
    let timer: number | null = null;

    const finish = (answer: boolean) => {
      if (answered) return;
      answered = true;
      if (timer !== null) scope.clearTimeout(timer);
      timer = null;
      for (const frame of frames) {
        try { frame.close(); } catch { /* already closed */ }
      }
      for (const encoder of encoders) {
        try { if (encoder.state !== "closed") encoder.close(); } catch { /* already closed */ }
      }
      resolve(answer);
    };

    timer = scope.setTimeout(() => finish(false), timeoutMs);

    for (const plan of [main, low]) {
      try {
        const encoder = new scope.VideoEncoder({
          output: () => {
            outputs += 1;
            if (outputs === 2) finish(true);
          },
          error: () => finish(false),
        });
        encoders.push(encoder);
        encoder.configure(
          encoderConfig(plan.choice, plan.size, plan.fps, plan.bitrateBps, "text"),
        );
        const frame = probeFrame(scope, plan.size, 0);
        if (frame === null) {
          finish(false);
          return;
        }
        frames.push(frame);
        encoder.encode(frame, { keyFrame: true });
      } catch {
        finish(false);
        return;
      }
    }
  });
}

let remembered: boolean | null = null;

/** The scope the real page has, or `null` where WebCodecs is absent. */
export function browserDualEncoderScope(): DualEncoderScope | null {
  if (typeof VideoEncoder === "undefined" || typeof VideoFrame === "undefined") return null;
  return {
    VideoEncoder,
    VideoFrame: VideoFrame as unknown as DualEncoderScope["VideoFrame"],
    setTimeout: (callback, ms) => globalThis.setTimeout(callback, ms) as unknown as number,
    clearTimeout: (timer) => globalThis.clearTimeout(timer),
  };
}

/**
 * The session's answer: the first start probes, every later start reads the same answer. `null`
 * where the page has no WebCodecs, which is a "no".
 */
export async function dualEncoderSupport(
  main: DualEncoderPlan,
  low: DualEncoderPlan,
): Promise<boolean> {
  if (remembered !== null) return remembered;
  const scope = browserDualEncoderScope();
  if (scope === null) return false;
  remembered = await probeDualEncoders(main, low, scope);
  return remembered;
}

/** Forgets the session's answer; tests use it. */
export function resetDualEncoderProbe(): void {
  remembered = null;
}
