// The push pipeline of a publication (T13, SS4; M5, MD-04): the encoded batches on their way to
// the share, in one invoke per batch, in order, so the frames reach the share in the order they
// were made. The encoder never waits for it.
//
//   - The worker hands one M4 frame batch per captured frame (`encodeBatch`). The pipeline keeps
//     its batches whole and hands them to the bridge untouched; only a skipped encoding forces a
//     batch to be rebuilt without its records.
//   - A batch that arrives while `MAX_PENDING_FRAMES` frames wait is not queued: the pipeline is
//     behind, and sending old frames only adds delay. That batch's encodings skip to their next
//     keyframes instead.
//   - A frame the share turns back (`dropped`), or an invoke that fails, breaks the chain a viewer
//     decodes: what waits for that encoding is dropped, and so is every frame of it up to the next
//     keyframe, which the encoder is asked for. The other encoding of a camera goes on.
//     `MAX_REFUSED_FRAMES` refusals in a row (a frame the share calls invalid) end the pipeline as
//     failed.
//   - A share that is not there any more (`stale` answers, or the call is over) ends the pipeline:
//     the owner waits for the backend's own end of the share.
//   - After the pipeline ended nothing is pushed and no hook is called.

import type { PushOutcome } from "../../bridge/screenShareBridge";
import {
  encodeFrameBatch,
  readFrameBatch,
  readFrameMessage,
} from "../../bridge/screenShareFrame";

import type { EncodedBatch } from "./encodeClient";
import type { EncodeChunkInfo } from "./encodeRuntime";

/** How many encoded frames may wait to be pushed. */
export const MAX_PENDING_FRAMES = 6;
/** How many refused frames in a row end the pipeline as failed. */
export const MAX_REFUSED_FRAMES = 5;

/** The refusals of a push that mean the share is over on the backend's side already. */
const OVER_CODES = ["screen_share_not_in_call", "screen_share_not_live"];

/** What the pipeline itself turned away, what the share turned back, and what it took. */
export interface PushPipelineStats {
  droppedPipeline: number;
  droppedHost: number;
  /** Frames the share accepted, per encoding, since the pipeline started. */
  sent: Record<number, number>;
}

/** The numbers of a pipeline that has not started. */
export function emptyPushStats(): PushPipelineStats {
  return { droppedPipeline: 0, droppedHost: 0, sent: {} };
}

export interface PushPipelineDependencies {
  /** Hands the share one already-laid-out batch and says what became of each record, in order. */
  push(batch: ArrayBuffer): Promise<PushOutcome[]>;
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
  /** One encoded batch, in the order the worker made it. */
  accept(batch: EncodedBatch): void;
  /** The chain of `encoding` is broken elsewhere: skip to its next keyframe, and ask for it. */
  skipToKeyframe(encoding: number): void;
  /** Ends the pipeline without a word. */
  close(): void;
  stats(): PushPipelineStats;
}

/**
 * `batch` without the records of the encodings that wait for a keyframe (only when one waits): the
 * normal path hands the worker's own batch on. Returns `null` when nothing is left.
 */
function withoutSkipped(
  batch: EncodedBatch,
  awaiting: ReadonlySet<number>,
): EncodedBatch | null {
  if (awaiting.size === 0) return batch;
  const read = readFrameBatch(batch.batch);
  if (read === null) return null;
  const kept: Array<{ subscription: number; message: ArrayBuffer }> = [];
  const frames: EncodeChunkInfo[] = [];
  for (let index = 0; index < read.records.length; index += 1) {
    const record = read.records[index]!;
    const frame = readFrameMessage(batch.batch, record.messageOffset, record.messageLength);
    if (frame === null) continue;
    if (awaiting.has(frame.header.encoding) && !frame.header.keyframe) continue;
    kept.push({
      subscription: record.subscription,
      message: batch.batch.slice(record.messageOffset, record.messageOffset + record.messageLength),
    });
    const info = batch.frames[index];
    if (info !== undefined) frames.push(info);
  }
  if (kept.length === 0) return null;
  if (kept.length === read.records.length) return batch;
  return {
    batch: encodeFrameBatch(read.number, kept),
    frames,
    stats: batch.stats,
  };
}

/** How many frame records `batch` carries. */
function recordsOf(batch: EncodedBatch): number {
  return readFrameBatch(batch.batch)?.records.length ?? batch.frames.length;
}

export function createPushPipeline(
  dependencies: PushPipelineDependencies,
  hooks: PushPipelineHooks,
): PushPipeline {
  let pending: EncodedBatch[] = [];
  let pendingFrames = 0;
  /** The encodings whose next frame must be a keyframe. */
  const awaitingKeyframe = new Set<number>();
  let pushing = false;
  let refused = 0;
  let closed = false;
  const stats = emptyPushStats();

  const clearAwaiting = (batch: EncodedBatch) => {
    for (const frame of batch.frames) {
      if (frame.keyframe) awaitingKeyframe.delete(frame.encoding);
    }
  };

  const dropEncodingFromPending = (encoding: number) => {
    let removed = 0;
    pending = pending.flatMap((batch) => {
      const read = readFrameBatch(batch.batch);
      if (read === null) return [batch];
      const kept: Array<{ subscription: number; message: ArrayBuffer }> = [];
      const frames: EncodeChunkInfo[] = [];
      for (let index = 0; index < read.records.length; index += 1) {
        const record = read.records[index]!;
        const frame = readFrameMessage(batch.batch, record.messageOffset, record.messageLength);
        if (frame === null) continue;
        if (frame.header.encoding === encoding) {
          removed += 1;
          continue;
        }
        kept.push({
          subscription: record.subscription,
          message: batch.batch.slice(record.messageOffset, record.messageOffset + record.messageLength),
        });
        const info = batch.frames[index];
        if (info !== undefined) frames.push(info);
      }
      if (kept.length === 0) return [];
      if (kept.length === read.records.length) return [batch];
      return [{ batch: encodeFrameBatch(read.number, kept), frames, stats: batch.stats }];
    });
    const keptFrames = pending.reduce((total, batch) => total + recordsOf(batch), 0);
    stats.droppedPipeline += removed;
    pendingFrames = keptFrames;
  };

  const skipToKeyframe = (encoding: number) => {
    dropEncodingFromPending(encoding);
    awaitingKeyframe.add(encoding);
    hooks.requestKeyframe(encoding);
  };

  const close = () => {
    closed = true;
    pending = [];
    pendingFrames = 0;
  };

  const drain = async () => {
    if (pushing) return;
    pushing = true;
    try {
      while (!closed) {
        if (pending.length === 0) return;
        const batch = pending.shift()!;
        pendingFrames -= recordsOf(batch);
        try {
          const outcomes = await dependencies.push(batch.batch);
          if (closed) return;
          if (outcomes.length !== batch.frames.length) {
            // An answer that does not match its batch breaks every encoding's chain.
            for (const frame of batch.frames) skipToKeyframe(frame.encoding);
            refused += 1;
            if (refused >= MAX_REFUSED_FRAMES) {
              close();
              hooks.onFailed();
              return;
            }
            continue;
          }
          for (let index = 0; index < batch.frames.length; index += 1) {
            const frame = batch.frames[index]!;
            const outcome = outcomes[index];
            if (outcome === "accepted") {
              refused = 0;
              stats.sent[frame.encoding] = (stats.sent[frame.encoding] ?? 0) + 1;
            } else if (outcome === "dropped") {
              stats.droppedHost += 1;
              skipToKeyframe(frame.encoding);
            } else {
              // The first stale record ends the pipeline: the share is gone
              // and the records after it have nothing to skip.
              close();
              hooks.onStale();
              return;
            }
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
          for (const frame of batch.frames) skipToKeyframe(frame.encoding);
        }
      }
    } finally {
      pushing = false;
    }
  };

  return {
    accept(batch) {
      if (closed) return;
      clearAwaiting(batch);
      const kept = withoutSkipped(batch, awaitingKeyframe);
      if (kept === null) {
        stats.droppedPipeline += recordsOf(batch);
        return;
      }
      const count = recordsOf(kept);
      if (pendingFrames + count > MAX_PENDING_FRAMES) {
        stats.droppedPipeline += count;
        for (const frame of kept.frames) skipToKeyframe(frame.encoding);
        return;
      }
      pending.push(kept);
      pendingFrames += count;
      void drain();
    },
    skipToKeyframe(encoding) {
      if (!closed) skipToKeyframe(encoding);
    },
    close,
    stats: () => ({ ...stats, sent: { ...stats.sent } }),
  };
}
