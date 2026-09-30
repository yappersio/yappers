// The push pipeline of a share (T13, SS4): the encoded frames on their way to the share, one raw
// invoke each, in order and one at a time, so the frames reach the share in the order they were
// made. The encoder never waits for it.
//
//   - A frame that arrives while `MAX_PENDING_FRAMES` wait is not queued: the pipeline is behind,
//     and sending old frames only adds delay. It skips to the next keyframe instead.
//   - A frame the share turns back (`dropped`), or an invoke that fails, breaks the chain a viewer
//     decodes: what waits is dropped, and so is every frame up to the next keyframe, which the
//     encoder is asked for. `MAX_REFUSED_FRAMES` refusals in a row (a frame the share calls
//     invalid) end the pipeline as failed.
//   - A share that is not there any more (`stale` answers, or the call is over) ends the pipeline:
//     the owner waits for the backend's own end of the share.
//   - After the pipeline ended nothing is pushed and no hook is called.

import type { PushOutcome } from "../../bridge/screenShareBridge";

import type { EncodedFrame } from "./encodeClient";

/** How many encoded frames may wait to be pushed. */
export const MAX_PENDING_FRAMES = 6;
/** How many refused frames in a row end the pipeline as failed. */
export const MAX_REFUSED_FRAMES = 5;

/** The refusals of a push that mean the share is over on the backend's side already. */
const OVER_CODES = ["screen_share_not_in_call", "screen_share_not_live"];

export interface PushPipelineDependencies {
  /** Hands the share one frame message and says what became of it. */
  push(message: ArrayBuffer): Promise<PushOutcome>;
  errorCode(error: unknown): string;
}

export interface PushPipelineHooks {
  /** The encoder's next frame should be a keyframe. */
  requestKeyframe(): void;
  /** The share is not there any more; the pipeline has ended. */
  onStale(): void;
  /** The share keeps refusing frames; the pipeline has ended. */
  onFailed(): void;
}

export interface PushPipeline {
  /** An encoded frame, in the order the encoder made them. */
  accept(frame: EncodedFrame): void;
  /** The chain is broken elsewhere: skip to the next keyframe, and ask the encoder for it. */
  skipToKeyframe(): void;
  /** Ends the pipeline without a word. */
  close(): void;
}

export function createPushPipeline(
  dependencies: PushPipelineDependencies,
  hooks: PushPipelineHooks,
): PushPipeline {
  let pending: EncodedFrame[] = [];
  let awaitingKeyframe = false;
  let pushing = false;
  let refused = 0;
  let closed = false;

  const skipToKeyframe = () => {
    pending = [];
    awaitingKeyframe = true;
    hooks.requestKeyframe();
  };

  const close = () => {
    closed = true;
    pending = [];
  };

  const drain = async () => {
    if (pushing) return;
    pushing = true;
    try {
      while (!closed) {
        const frame = pending.shift();
        if (frame === undefined) return;
        try {
          const outcome = await dependencies.push(frame.message);
          if (closed) return;
          if (outcome === "accepted") {
            refused = 0;
          } else if (outcome === "dropped") {
            skipToKeyframe();
          } else {
            close();
            hooks.onStale();
          }
        } catch (error) {
          if (closed) return;
          if (OVER_CODES.includes(dependencies.errorCode(error))) {
            close();
            hooks.onStale();
            return;
          }
          refused += 1;
          if (refused >= MAX_REFUSED_FRAMES) {
            close();
            hooks.onFailed();
            return;
          }
          skipToKeyframe();
        }
      }
    } finally {
      pushing = false;
    }
  };

  return {
    accept(frame) {
      if (closed) return;
      if (awaitingKeyframe) {
        if (!frame.keyframe) return;
        awaitingKeyframe = false;
      }
      if (pending.length >= MAX_PENDING_FRAMES) {
        skipToKeyframe();
        return;
      }
      pending.push(frame);
      void drain();
    },
    skipToKeyframe() {
      if (!closed) skipToKeyframe();
    },
    close,
  };
}
