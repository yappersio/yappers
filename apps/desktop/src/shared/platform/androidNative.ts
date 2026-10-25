interface AndroidMessageObject {
  postMessage(message: string): void;
  onmessage: ((event: { data: string }) => void) | null;
}
declare global { interface Window { HubNative?: AndroidMessageObject; } }

const waiting = new Map<string, { resolve(value: unknown): void; reject(reason: unknown): void; timeout: ReturnType<typeof setTimeout> }>();
let attached: AndroidMessageObject | undefined;
let sequence = 0;
let cleanupInstalled = false;

function cancelPending(): void {
  for (const pending of waiting.values()) {
    clearTimeout(pending.timeout);
    pending.reject(Object.assign(new Error("android_native_cancelled"), { code: "android_native_cancelled" }));
  }
  waiting.clear();
  attached = undefined;
}

/** The native listener accepts only the trusted main-frame app origin. No plaintext files or keys cross here. */
export function requestAndroidNative<T>(method: string, args: Record<string, unknown> = {}): Promise<T> {
  const native = window.HubNative;
  if (!native) return Promise.reject(Object.assign(new Error("android_native_unavailable"), { code: "android_native_unavailable" }));
  if (!cleanupInstalled) { window.addEventListener("pagehide", cancelPending); cleanupInstalled = true; }
  if (attached !== native) {
    if (attached) cancelPending();
    attached = native;
    native.onmessage = event => {
      let reply: { id?: unknown; ok?: unknown; value?: unknown; error?: unknown };
      try { reply = JSON.parse(event.data) as typeof reply; } catch { return; }
      if (typeof reply.id !== "string") return;
      const pending = waiting.get(reply.id);
      if (!pending) return;
      waiting.delete(reply.id); clearTimeout(pending.timeout);
      if (reply.ok === true) pending.resolve(reply.value);
      else {
        const code = typeof reply.error === "string" ? reply.error : "android_native_failed";
        pending.reject(Object.assign(new Error(code), { code }));
      }
    };
  }
  const id = `${Date.now()}-${++sequence}`;
  return new Promise<T>((resolve, reject) => {
    // The OS document picker can remain open while the user changes folders.
    const timeout = setTimeout(() => {
      waiting.delete(id);
      reject(Object.assign(new Error("android_native_timeout"), { code: "android_native_timeout" }));
    }, method === "updates.download" ? 900_000 : method === "updates.check" ? 30_000 : method.startsWith("files.") || method === "qr.scan" || method === "photos.pick" || method === "notifications.permission" || method === "microphone.permission" ? 300_000 : 10_000);
    waiting.set(id, { resolve: value => resolve(value as T), reject, timeout });
    try { native.postMessage(JSON.stringify({ id, method, args })); }
    catch (error) { waiting.delete(id); clearTimeout(timeout); reject(error); }
  });
}
