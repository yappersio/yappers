import { describe, expect, it, vi } from "vitest";

import type { PushOutcome } from "../../bridge/screenShareBridge";
import {
  encodeFrameBatch,
  encodeFrameMessage,
  readFrameBatch,
  readFrameMessage,
} from "../../bridge/screenShareFrame";

import type { EncodedBatch } from "./encodeClient";
import {
  createPushPipeline,
  MAX_PENDING_FRAMES,
  MAX_REFUSED_FRAMES,
  type PushPipelineHooks,
} from "./pushPipeline";

const GENERATION = 7n;

function message(encoding: number, sequence: number, keyframe = false, bytes = 4): ArrayBuffer {
  return encodeFrameMessage(
    {
      keyframe,
      codec: "h264_annexb",
      track: "camera",
      encoding,
      temporal: 0,
      generation: GENERATION,
      sequence,
      timestampUs: sequence * 33_333,
      captureUnixUs: 0,
    },
    new Uint8Array(bytes).fill(2),
  );
}

/** A batch of frames, as the encode worker posts one. */
function batch(...frames: Array<{ encoding: number; sequence: number; keyframe?: boolean }>): EncodedBatch {
  const records = frames.map((frame) => ({
    subscription: 0,
    message: message(frame.encoding, frame.sequence, frame.keyframe === true),
  }));
  return {
    batch: encodeFrameBatch(0, records),
    frames: frames.map((frame) => ({
      encoding: frame.encoding,
      keyframe: frame.keyframe === true,
      sequence: frame.sequence,
      bytes: 4,
    })),
    stats: [],
  };
}

/** The records of a pushed batch, as `encoding:sequence`. */
function sentRecord(push: ReturnType<typeof vi.fn>, call = -1): string[] {
  const [buffer] = push.mock.calls.at(call) as [ArrayBuffer];
  const read = readFrameBatch(buffer);
  return (read?.records ?? []).flatMap((record) => {
    const frame = readFrameMessage(buffer, record.messageOffset, record.messageLength);
    return frame === null ? [] : [`${frame.header.encoding}:${frame.header.sequence}`];
  });
}

async function tick() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

/** A pipeline whose pushes answer `outcome`, or fail with it when it is a refusal. */
function pipeline(outcome: PushOutcome | { code: string } = "accepted") {
  const push = vi.fn<(batch: ArrayBuffer) => Promise<PushOutcome[]>>(async (buffer) => {
    if (typeof outcome === "object") throw outcome;
    const count = readFrameBatch(buffer)?.records.length ?? 0;
    return Array.from({ length: count }, () => outcome);
  });
  const hooks: PushPipelineHooks = {
    requestKeyframe: vi.fn(),
    onStale: vi.fn(),
    onFailed: vi.fn(),
  };
  const errorCode = (error: unknown) => (error as { code?: string }).code ?? "backend_unavailable";
  return { push, hooks, pipeline: createPushPipeline({ push, errorCode }, hooks) };
}

describe("pushing one batch at a time", () => {
  it("hands the worker's own batch over, untouched", async () => {
    const p = pipeline();
    const encoded = batch(
      { encoding: 0, sequence: 1, keyframe: true },
      { encoding: 1, sequence: 1, keyframe: true },
    );
    p.pipeline.accept(encoded);
    await tick();
    expect(p.push).toHaveBeenCalledExactlyOnceWith(encoded.batch);
  });

  it("sends one batch after another, in the order the worker made them", async () => {
    const p = pipeline();
    let release: (outcomes: PushOutcome[]) => void = () => undefined;
    p.push.mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
    p.pipeline.accept(batch({ encoding: 0, sequence: 1, keyframe: true }));
    p.pipeline.accept(batch({ encoding: 0, sequence: 2 }));
    p.pipeline.accept(batch({ encoding: 0, sequence: 3 }));
    expect(p.push).toHaveBeenCalledTimes(1);
    release(["accepted"]);
    await tick();
    expect(p.push).toHaveBeenCalledTimes(3);
    expect([sentRecord(p.push, 0), sentRecord(p.push, 1), sentRecord(p.push, 2)]).toEqual([
      ["0:1"],
      ["0:2"],
      ["0:3"],
    ]);
  });
});

describe("a chain that breaks", () => {
  it("drops only the encoding the share turned back, from the batch the worker made", async () => {
    const p = pipeline();
    let release: (outcomes: PushOutcome[]) => void = () => undefined;
    p.push.mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
    p.pipeline.accept(batch({ encoding: 0, sequence: 1, keyframe: true }));
    release(["accepted"]);
    p.push.mockResolvedValueOnce(["accepted", "dropped"]);
    await tick();
    p.pipeline.accept(batch(
      { encoding: 0, sequence: 2 },
      { encoding: 1, sequence: 2 },
    ));
    await tick();
    expect(p.hooks.requestKeyframe).toHaveBeenCalledExactlyOnceWith(1);

    // The low encoding waits for its keyframe; the main frames still go.
    p.pipeline.accept(batch(
      { encoding: 0, sequence: 3 },
      { encoding: 1, sequence: 3 },
    ));
    await tick();
    expect(sentRecord(p.push)).toEqual(["0:3"]);

    p.pipeline.accept(batch(
      { encoding: 1, sequence: 4, keyframe: true },
      { encoding: 0, sequence: 4 },
    ));
    await tick();
    expect(sentRecord(p.push)).toEqual(["1:4", "0:4"]);
  });

  it("removes the waiting records of an encoding when told its chain broke elsewhere", async () => {
    const p = pipeline();
    let release: (outcomes: PushOutcome[]) => void = () => undefined;
    p.push.mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
    p.pipeline.accept(batch({ encoding: 0, sequence: 1, keyframe: true }));
    p.pipeline.accept(batch(
      { encoding: 0, sequence: 2 },
      { encoding: 1, sequence: 1 },
    ));
    p.pipeline.skipToKeyframe(1);
    expect(p.hooks.requestKeyframe).toHaveBeenCalledExactlyOnceWith(1);
    release(["accepted"]);
    await tick();
    expect(sentRecord(p.push)).toEqual(["0:2"]);
    expect(p.pipeline.stats()).toMatchObject({ droppedPipeline: 1 });
  });

  it("does not queue past the pending frame bound", async () => {
    const p = pipeline();
    let release: (outcomes: PushOutcome[]) => void = () => undefined;
    p.push.mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
    p.pipeline.accept(batch({ encoding: 0, sequence: 1, keyframe: true }));
    for (let sequence = 2; sequence <= MAX_PENDING_FRAMES + 2; sequence += 1) {
      p.pipeline.accept(batch({ encoding: 0, sequence }));
    }
    expect(p.hooks.requestKeyframe).toHaveBeenCalledOnce();
    release(["accepted"]);
    await tick();
    expect(p.push).toHaveBeenCalledTimes(1);
    p.pipeline.accept(batch({ encoding: 0, sequence: 20, keyframe: true }));
    await tick();
    expect(sentRecord(p.push)).toEqual(["0:20"]);
  });

  it("ends after too many refused pushes in a row", async () => {
    const p = pipeline({ code: "screen_share_invalid_frame" });
    for (let attempt = 0; attempt < MAX_REFUSED_FRAMES; attempt += 1) {
      p.pipeline.accept(batch({ encoding: 0, sequence: attempt + 1, keyframe: true }));
      await tick();
    }
    expect(p.hooks.onFailed).toHaveBeenCalledOnce();
  });

  it("ends when the share is not there any more", async () => {
    const p = pipeline();
    p.push.mockResolvedValueOnce(["stale"]);
    p.pipeline.accept(batch({ encoding: 0, sequence: 1, keyframe: true }));
    await tick();
    expect(p.hooks.onStale).toHaveBeenCalledOnce();
    p.pipeline.accept(batch({ encoding: 0, sequence: 2, keyframe: true }));
    await tick();
    expect(p.push).toHaveBeenCalledTimes(1);
  });

  it("stops at the first stale record and asks for no keyframe after it", async () => {
    const p = pipeline();
    let release: (outcomes: PushOutcome[]) => void = () => undefined;
    p.push.mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
    p.pipeline.accept(batch(
      { encoding: 0, sequence: 1, keyframe: true },
      { encoding: 0, sequence: 2, keyframe: true },
    ));
    p.pipeline.accept(batch(
      { encoding: 1, sequence: 1, keyframe: true },
      { encoding: 1, sequence: 2, keyframe: true },
    ));
    release(["accepted", "accepted"]);
    p.push.mockResolvedValueOnce(["stale", "dropped"]);
    await tick();
    expect(p.hooks.onStale).toHaveBeenCalledOnce();
    expect(p.hooks.requestKeyframe).not.toHaveBeenCalled();
  });

  it("counts what the pipeline and the share dropped", async () => {
    const p = pipeline();
    p.push.mockResolvedValueOnce(["accepted", "dropped"]);
    p.pipeline.accept(batch(
      { encoding: 0, sequence: 1, keyframe: true },
      { encoding: 1, sequence: 1, keyframe: true },
    ));
    await tick();
    expect(p.pipeline.stats()).toEqual({ droppedPipeline: 0, droppedHost: 1, sent: { 0: 1 } });
  });
});
