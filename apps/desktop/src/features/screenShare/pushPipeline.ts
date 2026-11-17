// The push pipeline of a publication (T13, SS4): the encoded frames on their way to the share, in
// one batch per invoke, in order, so the frames reach the share in the order they were made. The
// encoder never waits for it.
//
//   - Every frame that waits goes in ONE batch: an invoke while one is in flight is the batch after
//     it. The answer carries one outcome per record, in order.
//   - A frame that arrives while `MAX_PENDING_FRAMES` wait is not queued: the pipeline is behind,
//     and sending old frames only adds delay. That encoding skips to its next keyframe instead.
//   - A frame the share turns back (`dropped`), or an invoke that fails, breaks the chain a viewer
//     decodes: what waits for that encoding is dropped, and so is every frame of it up to the next
//     keyframe, which the encoder is asked for. The other encoding of a camera goes on.
//     `MAX_REFUSED_FRAMES` refusals in a row (a frame the share calls invalid) end the pipeline as
//     failed.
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
  /** Hands the share one batch of frame messages and says what became of each, in order. */
  push(messages: ArrayBuffer[]): Promise<PushOutcome[]>;
  errorCode(error: unknown): string;
}

export interface PushPipelineHooks {
  /** The encoder's next frame of this encoding should be a keyframe. */
  requestKeyframe(encoding: number): void;
  /** The share is not there any more; the pipeline has ended. */
  onStale(): void;
  /** The share keeps refusing frames; the pipeline has ended. */
  onFailed(): void;
}

export interface PushPipeline {
  /** An encoded frame, in the order the encoder made them. */
  accept(frame: EncodedFrame): void;
  /** The chain of `encoding` is broken elsewhere: skip to its next keyframe, and ask for it. */
  skipToKeyframe(encoding: number): void;
  /** Ends the pipeline without a word. */
  close(): void;
}

export function createPushPipeline(
  dependencies: PushPipelineDependencies,
  hooks: PushPipelineHooks,
): PushPipeline {
  let pending: EncodedFrame[] = [];
  /** The encodings whose next frame must be a keyframe. */
  const awaitingKeyframe = new Set<number>();
  let pushing = false;
  let refused = 0;
  let closed = false;

  const skipToKeyframe = (encoding: number) => {
    pending = pending.filter((frame) => frame.encoding !== encoding);
    awaitingKeyframe.add(encoding);
    hooks.requestKeyframe(encoding);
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
        if (pending.length === 0) return;
        // Everything that waits goes as one batch.
        const batch = pending;
        pending = [];
        try {
          const outcomes = await dependencies.push(batch.map((frame) => frame.message));
          if (closed) return;
          if (outcomes.length !== batch.length) {
            // An answer that does not match its batch breaks every encoding's chain.
            for (const frame of batch) skipToKeyframe(frame.encoding);
            refused += 1;
            if (refused >= MAX_REFUSED_FRAMES) {
              close();
              hooks.onFailed();
              return;
            }
            continue;
          }
          batch.forEach((frame, index) => {
            const outcome = outcomes[index];
            if (outcome === "accepted") {
              refused = 0;
            } else if (outcome === "dropped") {
              skipToKeyframe(frame.encoding);
            } else {
              close();
              hooks.onStale();
            }
          });
          if (closed) return;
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
          for (const frame of batch) skipToKeyframe(frame.encoding);
        }
      }
    } finally {
      pushing = false;
    }
  };

  return {
    accept(frame) {
      if (closed) return;
      if (awaitingKeyframe.has(frame.encoding)) {
        if (!frame.keyframe) return;
        awaitingKeyframe.delete(frame.encoding);
      }
      if (pending.length >= MAX_PENDING_FRAMES) {
        skipToKeyframe(frame.encoding);
        return;
      }
      pending.push(frame);
      void drain();
    },
    skipToKeyframe(encoding) {
      if (!closed) skipToKeyframe(encoding);
    },
    close,
  };
}
