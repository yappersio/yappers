/** A fresh realm lets an explicit retry recover even when a module import failed. */
export type EmojiWorkerResult<T> = { ok: true; value: T } | { ok: false; error: string };
export type EmojiDataWorker = Pick<Worker, "onmessage" | "onerror" | "onmessageerror" | "terminate">;

export function loadEmojiDataWorker<T>(create: () => EmojiDataWorker, timeoutMs = 30_000): Promise<T> {
  return new Promise((resolve, reject) => {
    let worker: EmojiDataWorker;
    try { worker = create(); }
    catch (error) { reject(error); return; }
    let settled = false;
    const finish = (result: EmojiWorkerResult<T>) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      worker.onmessage = null;
      worker.onerror = null;
      worker.onmessageerror = null;
      worker.terminate();
      if (result.ok) resolve(result.value);
      else reject(new Error(result.error));
    };
    const timer = setTimeout(() => finish({ ok: false, error: "emoji_data_worker_timeout" }), timeoutMs);
    worker.onmessage = (event: MessageEvent<EmojiWorkerResult<T>>) => finish(event.data);
    worker.onerror = (event) => {
      event.preventDefault();
      finish({ ok: false, error: event.message || "emoji_data_worker_unavailable" });
    };
    worker.onmessageerror = () => finish({ ok: false, error: "emoji_data_worker_message_unavailable" });
  });
}
