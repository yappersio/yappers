import { describe, expect, it, vi } from "vitest";

import type { PushOutcome } from "../../bridge/screenShareBridge";

import type { EncodedFrame } from "./encodeClient";
import {
  createPushPipeline,
  MAX_PENDING_FRAMES,
  MAX_REFUSED_FRAMES,
  type PushPipelineHooks,
} from "./pushPipeline";

function frame(sequence: number, keyframe = false): EncodedFrame {
  return { message: new ArrayBuffer(sequence), keyframe, sequence };
}

/** The sizes of the messages pushed, which name the frames. */
const sizes = (push: ReturnType<typeof vi.fn>) =>
  push.mock.calls.map(([message]) => (message as ArrayBuffer).byteLength);

async function tick() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

/** A pipeline whose pushes answer `outcome`, or fail with it when it is a refusal. */
function pipeline(outcome: PushOutcome | { code: string } = "accepted") {
  const push = vi.fn<(message: ArrayBuffer) => Promise<PushOutcome>>(async () => {
    if (typeof outcome === "object") throw outcome;
    return outcome;
  });
  const hooks: PushPipelineHooks = {
    requestKeyframe: vi.fn(),
    onStale: vi.fn(),
    onFailed: vi.fn(),
  };
  const errorCode = (error: unknown) => (error as { code?: string }).code ?? "backend_unavailable";
  return { push, hooks, pipeline: createPushPipeline({ push, errorCode }, hooks) };
}

describe("pushing in order", () => {
  it("pushes the frames in the order they were made, one at a time", async () => {
    const p = pipeline();
    let release: (outcome: PushOutcome) => void = () => undefined;
    p.push.mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
    p.pipeline.accept(frame(1, true));
    p.pipeline.accept(frame(2));
    p.pipeline.accept(frame(3));
    expect(sizes(p.push)).toEqual([1]);
    release("accepted");
    await tick();
    expect(sizes(p.push)).toEqual([1, 2, 3]);
    expect(p.hooks.requestKeyframe).not.toHaveBeenCalled();
  });

  it("hands each frame's own message over", async () => {
    const p = pipeline();
    const first = frame(4, true);
    p.pipeline.accept(first);
    await tick();
    expect(p.push).toHaveBeenCalledExactlyOnceWith(first.message);
  });
});

describe("a chain that breaks", () => {
  it("skips to the next keyframe when the share turns a frame back", async () => {
    const p = pipeline();
    p.push.mockResolvedValueOnce("dropped");
    p.pipeline.accept(frame(1, true));
    p.pipeline.accept(frame(2));
    await tick();
    expect(p.hooks.requestKeyframe).toHaveBeenCalledOnce();
    // What depends on the frame turned back is not pushed.
    p.pipeline.accept(frame(3));
    p.pipeline.accept(frame(4));
    await tick();
    expect(sizes(p.push)).toEqual([1]);
    p.pipeline.accept(frame(5, true));
    p.pipeline.accept(frame(6));
    await tick();
    expect(sizes(p.push)).toEqual([1, 5, 6]);
  });

  it("skips to the next keyframe when the pushes fall behind the encoder", async () => {
    const p = pipeline();
    let release: (outcome: PushOutcome) => void = () => undefined;
    p.push.mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
    p.pipeline.accept(frame(1, true));
    for (let sequence = 2; sequence <= MAX_PENDING_FRAMES + 2; sequence += 1) {
      p.pipeline.accept(frame(sequence));
    }
    expect(p.hooks.requestKeyframe).toHaveBeenCalledOnce();
    release("accepted");
    await tick();
    // What waited went with the chain.
    expect(sizes(p.push)).toEqual([1]);
    p.pipeline.accept(frame(20, true));
    await tick();
    expect(sizes(p.push)).toEqual([1, 20]);
  });

  it("queues as many frames as it may, and no more", async () => {
    const p = pipeline();
    let release: (outcome: PushOutcome) => void = () => undefined;
    p.push.mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
    p.pipeline.accept(frame(1, true));
    for (let sequence = 2; sequence <= MAX_PENDING_FRAMES + 1; sequence += 1) {
      p.pipeline.accept(frame(sequence));
    }
    expect(p.hooks.requestKeyframe).not.toHaveBeenCalled();
    release("accepted");
    await tick();
    expect(sizes(p.push)).toHaveLength(MAX_PENDING_FRAMES + 1);
  });

  it("asks the encoder for a keyframe when told the chain broke elsewhere", async () => {
    const p = pipeline();
    p.pipeline.accept(frame(1, true));
    await tick();
    p.pipeline.skipToKeyframe();
    expect(p.hooks.requestKeyframe).toHaveBeenCalledOnce();
    p.pipeline.accept(frame(2));
    await tick();
    expect(sizes(p.push)).toEqual([1]);
    p.pipeline.accept(frame(3, true));
    await tick();
    expect(sizes(p.push)).toEqual([1, 3]);
  });
});

describe("refused frames", () => {
  it("skips to the next keyframe after one, and forgets it after an accepted frame", async () => {
    const p = pipeline();
    for (let round = 0; round < MAX_REFUSED_FRAMES * 2; round += 1) {
      p.push.mockRejectedValueOnce({ code: "screen_share_invalid_frame" });
      p.pipeline.accept(frame(round * 2 + 1, true));
      await tick();
      p.pipeline.accept(frame(round * 2 + 2, true));
      await tick();
    }
    expect(p.hooks.onFailed).not.toHaveBeenCalled();
    expect(p.hooks.requestKeyframe).toHaveBeenCalledTimes(MAX_REFUSED_FRAMES * 2);
  });

  it("ends as failed when the share keeps refusing frames in a row", async () => {
    const p = pipeline({ code: "screen_share_invalid_frame" });
    for (let round = 1; round <= MAX_REFUSED_FRAMES; round += 1) {
      expect(p.hooks.onFailed).not.toHaveBeenCalled();
      p.pipeline.accept(frame(round, true));
      await tick();
    }
    expect(p.hooks.onFailed).toHaveBeenCalledOnce();
    expect(p.hooks.requestKeyframe).toHaveBeenCalledTimes(MAX_REFUSED_FRAMES - 1);
    // It has ended: nothing more is pushed.
    p.pipeline.accept(frame(99, true));
    await tick();
    expect(p.push).toHaveBeenCalledTimes(MAX_REFUSED_FRAMES);
  });

  it("takes any other failure of the invoke for a refusal too", async () => {
    const p = pipeline();
    p.push.mockRejectedValueOnce(new TypeError("Failed to fetch"));
    p.pipeline.accept(frame(1, true));
    await tick();
    expect(p.hooks.requestKeyframe).toHaveBeenCalledOnce();
    expect(p.hooks.onFailed).not.toHaveBeenCalled();
  });
});

describe("a share that is not there any more", () => {
  it("ends on a stale answer and says so once", async () => {
    const p = pipeline();
    p.push.mockResolvedValueOnce("stale");
    p.pipeline.accept(frame(1, true));
    p.pipeline.accept(frame(2));
    await tick();
    expect(p.hooks.onStale).toHaveBeenCalledOnce();
    p.pipeline.accept(frame(3, true));
    await tick();
    expect(p.push).toHaveBeenCalledTimes(1);
    expect(p.hooks.onStale).toHaveBeenCalledOnce();
  });

  it.each(["screen_share_not_in_call", "screen_share_not_live"])(
    "ends on a push refused as %s",
    async (code) => {
      const p = pipeline({ code });
      p.pipeline.accept(frame(1, true));
      await tick();
      expect(p.hooks.onStale).toHaveBeenCalledOnce();
      expect(p.hooks.onFailed).not.toHaveBeenCalled();
      expect(p.hooks.requestKeyframe).not.toHaveBeenCalled();
    },
  );
});

describe("closing", () => {
  it("pushes nothing more and calls no hook, whatever is on its way", async () => {
    const p = pipeline();
    let release: (outcome: PushOutcome) => void = () => undefined;
    p.push.mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
    p.pipeline.accept(frame(1, true));
    p.pipeline.accept(frame(2));
    p.pipeline.close();
    release("dropped");
    await tick();
    p.pipeline.accept(frame(3, true));
    p.pipeline.skipToKeyframe();
    await tick();
    expect(sizes(p.push)).toEqual([1]);
    expect(p.hooks.requestKeyframe).not.toHaveBeenCalled();
    expect(p.hooks.onStale).not.toHaveBeenCalled();
    expect(p.hooks.onFailed).not.toHaveBeenCalled();
  });

  it("stays quiet about a failure that comes back after it was closed", async () => {
    const p = pipeline();
    let fail: (error: unknown) => void = () => undefined;
    p.push.mockReturnValueOnce(new Promise((_resolve, reject) => (fail = reject)));
    p.pipeline.accept(frame(1, true));
    p.pipeline.close();
    fail({ code: "screen_share_not_in_call" });
    await tick();
    expect(p.hooks.onStale).not.toHaveBeenCalled();
  });
});
