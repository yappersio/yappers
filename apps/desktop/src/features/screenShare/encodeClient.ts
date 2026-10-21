// The page's side of the encode worker (T13, SS4): the requests it takes, and the frames and the
// failure it reports. The share controller drives it; a test stands in for the worker.

import type {
  EncodeRequest,
  EncodeResponse,
  EncodeStart,
  EncodeTargets,
} from "./encodeRuntime";
import { sendFrameSource } from "./frameChannel";

export type EncodeWorkerRequest = Exclude<EncodeRequest, { type: "start" | "source" }>
  | ({ type: "start"; port: MessagePort } & Omit<EncodeStart, "readable">)
  | { type: "source"; port: MessagePort };

/** One encoded frame, as a frame message (`bridge/screenShareFrame.ts`) ready to push. */
export interface EncodedFrame {
  message: ArrayBuffer;
  keyframe: boolean;
  sequence: number;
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

export function createEncodeClient(
  handlers: EncodeHandlers,
  createWorker: () => EncodeWorkerLike = browserEncodeWorker,
): EncodeClient {
  const worker = createWorker();
  let stopped = false;
  let source: ReturnType<typeof sendFrameSource> | undefined;
  const moveSource = (readable: ReadableStream<VideoFrame>, request: Omit<EncodeStart, "readable"> | null) => {
    source?.cancel();
    source = sendFrameSource(readable);
    try {
      worker.postMessage(request === null ? { type: "source", port: source.port }
        : { type: "start", ...request, port: source.port }, [source.port]);
    } catch (error) {
      source.cancel();
      source.port.close();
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
