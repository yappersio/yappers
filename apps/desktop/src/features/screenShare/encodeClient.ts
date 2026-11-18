// The page's side of the encode worker (T13, SS4): the requests it takes, and the frames and the
// failure it reports. The share controller drives it; a test stands in for the worker. Where the
// webview transfers streams (Chromium), the capture stream itself moves to the worker, so its
// frames never touch the page's thread; elsewhere (WKWebView) one frame crosses per worker pull
// (`frameChannel.ts`).

import type {
  EncodeRequest,
  EncodeResponse,
  EncodeStart,
  EncodeTargets,
} from "./encodeRuntime";
import { sendFrameSource } from "./frameChannel";

/** Where the worker reads frames from: the capture stream itself, or a port that pulls them. */
export type EncodeFrameInput = { readable: ReadableStream<VideoFrame> } | { port: MessagePort };

export type EncodeWorkerRequest = Exclude<EncodeRequest, { type: "start" | "source" }>
  | ({ type: "start" } & EncodeFrameInput & Omit<EncodeStart, "readable">)
  | ({ type: "source" } & EncodeFrameInput);

/** One encoded frame, as a frame message (`bridge/screenShareFrame.ts`) ready to push. */
export interface EncodedFrame {
  message: ArrayBuffer;
  keyframe: boolean;
  sequence: number;
  /** The encoding this frame belongs to: `0` main, `1` a camera's low one. */
  encoding: number;
}

export interface EncodeHandlers {
  /** An encoded frame, in order. */
  onFrame(frame: EncodedFrame): void;
  /** The encoder or the capture failed; the worker has stopped. */
  onError(message: string): void;
}

/** What the client needs of a worker. */
export interface EncodeWorkerLike {
  postMessage(message: EncodeWorkerRequest, transfer?: Transferable[]): void;
  terminate(): void;
  onmessage: ((event: MessageEvent<EncodeResponse>) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
}

export interface EncodeClient {
  /** Starts encoding demand-driven frames over a transferable port. */
  start(input: EncodeStart): void;
  /** A new capture track: its frames replace the old ones', and the next frame is a keyframe. */
  replaceSource(readable: ReadableStream<VideoFrame>): void;
  setTargets(targets: EncodeTargets): void;
  /** Encodes the next frame as a keyframe. */
  requestKeyframe(): void;
  /** Stops the worker; no handler is called afterwards. */
  stop(): void;
}

export function browserEncodeWorker(): EncodeWorkerLike {
  return new Worker(new URL("./encode.worker.ts", import.meta.url), {
    type: "module",
    name: "hub-screen-encode",
  });
}

let streamsTransfer: boolean | null = null;

/** Whether this webview moves a `ReadableStream` to a worker (Chromium does, WebKit does not). */
export function transfersStreams(): boolean {
  if (streamsTransfer === null) {
    const { port1, port2 } = new MessageChannel();
    try {
      const probe = new ReadableStream();
      port1.postMessage(probe, [probe as unknown as Transferable]);
      streamsTransfer = true;
    } catch {
      streamsTransfer = false;
    } finally {
      port1.close();
      port2.close();
    }
  }
  return streamsTransfer;
}

export function createEncodeClient(
  handlers: EncodeHandlers,
  createWorker: () => EncodeWorkerLike = browserEncodeWorker,
  moveStreams: boolean = transfersStreams(),
): EncodeClient {
  const worker = createWorker();
  let stopped = false;
  let source: ReturnType<typeof sendFrameSource> | undefined;
  const moveSource = (readable: ReadableStream<VideoFrame>, request: Omit<EncodeStart, "readable"> | null) => {
    source?.cancel();
    source = undefined;
    const kind = request === null
      ? { type: "source" as const }
      : { type: "start" as const, ...request };
    if (moveStreams) {
      worker.postMessage({ ...kind, readable }, [readable as unknown as Transferable]);
      return;
    }
    const pulled = sendFrameSource(readable);
    source = pulled;
    try {
      worker.postMessage({ ...kind, port: pulled.port }, [pulled.port]);
    } catch (error) {
      pulled.cancel();
      pulled.port.close();
      throw error;
    }
  };
  worker.onmessage = (event) => {
    if (stopped) return;
    const response = event.data;
    if (response.type === "chunk") {
      handlers.onFrame({
        message: response.message,
        keyframe: response.keyframe,
        sequence: response.sequence,
        encoding: response.encoding,
      });
    } else {
      handlers.onError(response.message);
    }
  };
  worker.onerror = (event) => {
    if (!stopped) handlers.onError(event.message || "the encode worker failed");
  };
  return {
    start(input) {
      const { readable, ...settings } = input;
      moveSource(readable, settings);
    },
    replaceSource(readable) {
      moveSource(readable, null);
    },
    setTargets(targets) {
      worker.postMessage({ type: "targets", ...targets });
    },
    requestKeyframe() {
      worker.postMessage({ type: "keyframe" });
    },
    stop() {
      if (stopped) return;
      stopped = true;
      source?.cancel();
      try { worker.postMessage({ type: "stop" }); }
      finally { worker.terminate(); }
    },
  };
}
