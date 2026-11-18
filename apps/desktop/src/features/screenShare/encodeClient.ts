// The page's side of the encode worker (T13, SS4): the requests it takes, and the frame batches and
// failures it reports. The publisher drives it; a test stands in for the worker.
//
// Where the webview transfers streams (Chromium), the capture stream itself moves to the worker,
// so its frames never touch the page's thread. Elsewhere (WKWebView) one frame crosses per worker
// pull (`frameChannel.ts`), or, for a camera where the worker has a `MediaStreamTrackProcessor`,
// the camera track itself moves to the worker and is read there (M5, MD-13).

import { readFrameBatch } from "../../bridge/screenShareFrame";
import type {
  EncodeChunkInfo,
  EncodeEncodingStats,
  EncodeRequest,
  EncodeResponse,
  EncodeStart,
  EncodeTargets,
} from "./encodeRuntime";
import { sendFrameSource } from "./frameChannel";

/** Where the worker reads frames from: a stream, a port that pulls them, or a camera track. */
export type EncodeFrameInput =
  | { readable: ReadableStream<VideoFrame> }
  | { port: MessagePort }
  | { cameraTrack: MediaStreamTrack };

export type EncodeWorkerRequest =
  | Exclude<EncodeRequest, { type: "start" | "source" }>
  | ({ type: "start" } & EncodeFrameInput & Omit<EncodeStart, "readable">)
  | ({ type: "source" } & EncodeFrameInput)
  | { type: "probe" };

/** One batch of encoded frames, as the worker posted it: an M4 frame batch. */
export interface EncodedBatch {
  batch: ArrayBuffer;
  frames: readonly EncodeChunkInfo[];
  stats: readonly EncodeEncodingStats[];
}

export interface EncodeHandlers {
  /** The frames the encoders produced since the previous batch, in order. */
  onBatch(batch: EncodedBatch): void;
  /** The encoder or the capture failed; the worker has stopped. */
  onError(message: string): void;
}

/** What the worker can do, probed once. */
export interface EncodeWorkerCapabilities {
  /** The worker's own `MediaStreamTrackProcessor`: WebKit's camera capture path (MD-13). */
  trackProcessor: boolean;
}

/** What the client needs of a worker. */
export interface EncodeWorkerLike {
  postMessage(message: EncodeWorkerRequest, transfer?: Transferable[]): void;
  terminate(): void;
  onmessage: ((event: MessageEvent<EncodeResponse>) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
}

export interface EncodeClient {
  /** Starts encoding the capture's frames. */
  start(input: Omit<EncodeStart, "readable"> & EncodeFrameInput): void;
  /** A new capture source: its frames replace the old ones', and every encoding's next is a keyframe. */
  replaceSource(input: EncodeFrameInput): void;
  setTargets(targets: EncodeTargets): void;
  /** Encodes the next frame of `encoding` as a keyframe. */
  requestKeyframe(encoding: number): void;
  /** What the worker has, probed once. */
  workerCapabilities(): Promise<EncodeWorkerCapabilities>;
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
  let capabilities: EncodeWorkerCapabilities | null = null;
  let probing: Promise<EncodeWorkerCapabilities> | null = null;
  let probeAnswer: ((answer: EncodeWorkerCapabilities) => void) | null = null;

  const moveSource = (
    input: EncodeFrameInput,
    request: Omit<EncodeStart, "readable"> | null,
  ) => {
    source?.cancel();
    source = undefined;
    const kind = request === null
      ? { type: "source" as const }
      : { type: "start" as const, ...request };
    if ("cameraTrack" in input) {
      worker.postMessage({ ...kind, ...input }, [input.cameraTrack as unknown as Transferable]);
      return;
    }
    if ("readable" in input) {
      if (moveStreams) {
        worker.postMessage(
          { ...kind, readable: input.readable },
          [input.readable as unknown as Transferable],
        );
        return;
      }
      const pulled = sendFrameSource(input.readable);
      source = pulled;
      try {
        worker.postMessage({ ...kind, port: pulled.port }, [pulled.port]);
      } catch (error) {
        pulled.cancel();
        pulled.port.close();
        throw error;
      }
      return;
    }
    worker.postMessage({ ...kind, port: input.port }, [input.port]);
  };

  worker.onmessage = (event) => {
    if (stopped) return;
    const response = event.data;
    if (response.type === "chunks") {
      handlers.onBatch({ batch: response.batch, frames: response.frames, stats: response.stats });
    } else if (response.type === "probe") {
      capabilities = { trackProcessor: response.trackProcessor };
      probeAnswer?.(capabilities);
      probeAnswer = null;
    } else {
      handlers.onError(response.message);
    }
  };
  worker.onerror = (event) => {
    if (!stopped) handlers.onError(event.message || "the encode worker failed");
  };

  return {
    start(input) {
      const settings = { ...input } as Record<string, unknown>;
      delete settings.readable;
      delete settings.port;
      delete settings.cameraTrack;
      moveSource(input, settings as unknown as Omit<EncodeStart, "readable">);
    },
    replaceSource(input) {
      moveSource(input, null);
    },
    setTargets(targets) {
      worker.postMessage({ type: "targets", ...targets });
    },
    requestKeyframe(encoding) {
      worker.postMessage({ type: "keyframe", encoding });
    },
    workerCapabilities() {
      if (capabilities !== null) return Promise.resolve(capabilities);
      if (probing !== null) return probing;
      probing = new Promise<EncodeWorkerCapabilities>((resolve) => {
        probeAnswer = (answer) => {
          probing = null;
          resolve(answer);
        };
        worker.postMessage({ type: "probe" });
      });
      return probing;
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

/** The individual frame messages of an encoded batch, for a bridge that has no batch entry. */
export function splitBatchMessages(batch: ArrayBuffer): ArrayBuffer[] {
  const read = readFrameBatch(batch);
  if (read === null) return [];
  return read.records.map((record) =>
    batch.slice(record.messageOffset, record.messageOffset + record.messageLength),
  );
}
