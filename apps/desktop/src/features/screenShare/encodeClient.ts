// The page's side of the encode worker (T13, SS4): the requests it takes, and the frames and the
// failure it reports. The share controller drives it; a test stands in for the worker.

import type {
  EncodeRequest,
  EncodeResponse,
  EncodeStart,
  EncodeTargets,
} from "./encodeRuntime";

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
  postMessage(message: EncodeRequest, transfer?: Transferable[]): void;
  terminate(): void;
  onmessage: ((event: MessageEvent<EncodeResponse>) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
}

export interface EncodeClient {
  /** Starts encoding the frames of `input.readable`, which moves to the worker. */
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
      worker.postMessage({ type: "start", ...input }, [input.readable]);
    },
    replaceSource(readable) {
      worker.postMessage({ type: "source", readable }, [readable]);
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
      worker.postMessage({ type: "stop" });
      worker.terminate();
    },
  };
}
