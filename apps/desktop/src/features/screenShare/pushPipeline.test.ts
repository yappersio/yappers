import { describe, expect, it, vi } from "vitest";

import type { PushOutcome } from "../../bridge/screenShareBridge";

import type { EncodedFrame } from "./encodeClient";
import {
  createPushPipeline,
  MAX_PENDING_FRAMES,
  MAX_REFUSED_FRAMES,
  type PushPipelineHooks,
} from "./pushPipeline";

function frame(sequence: number, keyframe = false, encoding = 0): EncodedFrame {
  // The message's size names the frame's sequence, as the old test used it.
  return { message: new ArrayBuffer(sequence), keyframe, sequence, encoding };
}

/** The sequences sent, batch after batch. */
const sent = (push: ReturnType<typeof vi.fn>) =>
  push.mock.calls.map(([messages]) =>
    (messages as ArrayBuffer[]).map((message) => message.byteLength),
  );

async function tick() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

/** A pipeline whose pushes answer `outcome`, or fail with it when it is a refusal. */
function pipeline(outcome: PushOutcome | { code: string } = "accepted") {
  const push = vi.fn<(messages: ArrayBuffer[]) => Promise<PushOutcome[]>>(async (messages) => {
    if (typeof outcome === "object") throw outcome;
    return messages.map(() => outcome);
  });
  const hooks: PushPipelineHooks = {
    requestKeyframe: vi.fn(),
    onStale: vi.fn(),
    onFailed: vi.fn(),
  };
  const errorCode = (error: unknown) => (error as { code?: string }).code ?? "backend_unavailable";
  return { push, hooks, pipeline: createPushPipeline({ push, errorCode }, hooks) };
}

describe("pushing in one batch", () => {
  it("sends everything that waits as one batch, then the next", async () => {
    const p = pipeline();
    let release: (outcomes: PushOutcome[]) => void = () => undefined;
    p.push.mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
    p.pipeline.accept(frame(1, true));
    p.pipeline.accept(frame(2));
    p.pipeline.accept(frame(3));
    expect(sent(p.push)).toEqual([[1]]);
    release(["accepted"]);
    await tick();
    expect(sent(p.push)).toEqual([[1], [2, 3]]);
    expect(p.hooks.requestKeyframe).not.toHaveBeenCalled();
  });

  it("hands each frame's own message over", async () => {
    const p = pipeline();
    const first = frame(4, true);
    p.pipeline.accept(first);
    await tick();
    expect(p.push).toHaveBeenCalledExactlyOnceWith([first.message]);
  });
});

describe("a chain that breaks", () => {
  it("skips only the encoding the share turned back", async () => {
    const p = pipeline();
    let release: (outcomes: PushOutcome[]) => void = () => undefined;
    p.push.mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
    p.pipeline.accept(frame(1, true, 0));
    p.pipeline.accept(frame(2, true, 1));
    p.pipeline.accept(frame(3, true, 0));
    release(["accepted"]);
    p.push.mockResolvedValueOnce(["dropped", "accepted"]);
    await tick();
    // The dropped record is encoding 1; the other frame of the batch went on.
    expect(p.hooks.requestKeyframe).toHaveBeenCalledExactlyOnceWith(1);
    p.pipeline.accept(frame(4, false, 1));
    p.pipeline.accept(frame(5, false, 0));
    await tick();
    expect(sent(p.push)).toEqual([[1], [2, 3], [5]]);
    p.pipeline.accept(frame(6, true, 1));
    await tick();
    expect(sent(p.push)).toEqual([[1], [2, 3], [5], [6]]);
  });

  it("skips to the next keyframe when the pushes fall behind the encoder", async () => {
    const p = pipeline();
    let release: (outcomes: PushOutcome[]) => void = () => undefined;
    p.push.mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
    p.pipeline.accept(frame(1, true));
    for (let sequence = 2; sequence <= MAX_PENDING_FRAMES + 2; sequence += 1) {
      p.pipeline.accept(frame(sequence));
    }
    expect(p.hooks.requestKeyframe).toHaveBeenCalledOnce();
    release(["accepted"]);
    await tick();
    // The waiting frames before the overflow went with the chain.
    expect(sent(p.push)).toEqual([[1]]);
    p.pipeline.accept(frame(20, true));
    await tick();
    expect(sent(p.push)).toEqual([[1], [20]]);
  });

  it("queues as many frames as it may, and no more", async () => {
    const p = pipeline();
    let release: (outcomes: PushOutcome[]) => void = () => undefined;
    p.push.mockReturnValueOnce(new Promise((resolve) => (release = resolve)));
    p.pipeline.accept(frame(1, true));
    for (let sequence = 2; sequence <= MAX_PENDING_FRAMES + 1; sequence += 1) {
      p.pipeline.accept(frame(sequence));
    }
    expect(p.hooks.requestKeyframe).not.toHaveBeenCalled();
    release(["accepted"]);
    await tick();
    expect(sent(p.push).flat()).toHaveLength(MAX_PENDING_FRAMES + 1);
  });

  it("asks the encoder for a keyframe when told the chain broke elsewhere", async () => {
    const p = pipeline();
    p.pipeline.accept(frame(1, true));
    await tick();
    p.pipeline.skipToKeyframe(0);
    expect(p.hooks.requestKeyframe).toHaveBeenCalledExactlyOnceWith(0);
    p.pipeline.accept(frame(2, false));
    await tick();
    expect(sent(p.push)).toEqual([[1]]);
  });

  it("ends after too many refusals in a row", async () => {
    const p = pipeline({ code: "screen_share_invalid_frame" });
    for (let attempt = 0; attempt < MAX_REFUSED_FRAMES; attempt += 1) {
      p.pipeline.accept(frame(attempt + 1, true));
      await tick();
    }
    expect(p.hooks.onFailed).toHaveBeenCalledOnce();
  });

  it("ends when the share is not there any more", async () => {
    const p = pipeline();
    p.push.mockResolvedValueOnce(["stale"]);
    p.pipeline.accept(frame(1, true));
    await tick();
    expect(p.hooks.onStale).toHaveBeenCalledOnce();
    p.pipeline.accept(frame(2, true));
    await tick();
    expect(sent(p.push)).toEqual([[1]]);
  });
});
