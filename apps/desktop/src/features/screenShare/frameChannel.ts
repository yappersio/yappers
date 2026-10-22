// WKWebView can transfer VideoFrame and MessagePort, but not ReadableStream.
// One worker pull permits one read; the capture retains no additional frame queue.
type FrameReply = { frame: VideoFrame } | { done: true } | { error: string };

export function sendFrameSource(readable: ReadableStream<VideoFrame>): {
  port: MessagePort;
  cancel(): void;
} {
  const { port1, port2 } = new MessageChannel();
  const reader = readable.getReader();
  let closed = false;
  let reading = false;
  const cancel = () => {
    if (closed) return;
    closed = true;
    port1.close();
    void reader.cancel().catch(() => undefined).finally(() => reader.releaseLock());
  };
  port1.onmessage = async ({ data }: MessageEvent<"pull" | "cancel">) => {
    if (data === "cancel") { cancel(); return; }
    if (closed || reading) return;
    reading = true;
    try {
      const { done, value } = await reader.read();
      if (closed) { value?.close(); return; }
      if (done) {
        port1.postMessage({ done: true } satisfies FrameReply);
        cancel();
      } else {
        try { port1.postMessage({ frame: value } satisfies FrameReply, [value]); }
        finally { value.close(); }
      }
    } catch (error) {
      if (!closed) {
        port1.postMessage({ error: error instanceof Error ? error.message : String(error) } satisfies FrameReply);
        cancel();
      }
    } finally { reading = false; }
  };
  return { port: port2, cancel };
}

export function receiveFrameSource(port: MessagePort): ReadableStream<VideoFrame> {
  let closed = false;
  let pulled: (() => void) | undefined;
  return new ReadableStream<VideoFrame>({
    start(controller) {
      port.onmessage = ({ data }: MessageEvent<FrameReply>) => {
        if (closed) { if ("frame" in data) data.frame.close(); return; }
        if ("frame" in data) controller.enqueue(data.frame);
        else {
          closed = true;
          port.close();
          if ("error" in data) controller.error(new Error(data.error));
          else controller.close();
        }
        pulled?.();
        pulled = undefined;
      };
    },
    pull() {
      return new Promise<void>((resolve) => { pulled = resolve; port.postMessage("pull"); });
    },
    cancel() {
      closed = true;
      port.postMessage("cancel");
      port.close();
      pulled?.();
      pulled = undefined;
    },
  }, { highWaterMark: 0 });
}
