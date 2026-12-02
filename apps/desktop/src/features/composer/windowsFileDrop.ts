// Windows WebView2 file drops (round 3): the page hands the dropped `File` objects to the host,
// which reads their real paths and grants them under a random id; the host then tells the page
// that the grant is ready, and the page adds the files by that id. Without the WebView2 API, or
// without the grant in time, the caller falls back to the streamed staging path.

import { listen as tauriListen } from "@tauri-apps/api/event";

/** The host's one word that a drop's paths are granted. */
export const FILE_DROP_GRANTED_EVENT = "yappers://file-drop-granted";

/** How long a drop waits for the host's grant before staging its bytes instead. */
export const FILE_DROP_GRANT_TIMEOUT_MS = 1_500;

/** The WebView2 page half that posts DOM objects to the host. */
export interface WebView2FileDropHost {
  postMessageWithAdditionalObjects(message: unknown, files: ArrayLike<unknown>): void;
}

/** The handoff a drop uses: resolves with a granted drop id, or null when there is no grant. */
export interface FileDropTransport {
  begin(files: readonly File[]): Promise<string | null>;
}

type ChromeHost = { chrome?: { webview?: Partial<WebView2FileDropHost> } };
export type FileDropListen = <T>(
  event: string,
  handler: (event: { payload: T }) => void,
) => Promise<() => void>;

/** The WebView2 handoff where this page has it, or null. */
export function webviewFileDropHost(
  host: ChromeHost = globalThis as unknown as ChromeHost,
): WebView2FileDropHost | null {
  const webview = host.chrome?.webview;
  return typeof webview?.postMessageWithAdditionalObjects === "function"
    ? (webview as WebView2FileDropHost)
    : null;
}

/** A fresh 32-hex drop id: the page's only name for this drop on the host. */
export function newDropId(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/**
 * The default transport: post the files with a fresh id, wait for the host's grant event for that
 * same id, and give up after `FILE_DROP_GRANT_TIMEOUT_MS`. The listener is registered before the
 * post so a quick host cannot get ahead of it.
 */
export function windowsFileDropTransport(
  host: ChromeHost = globalThis as unknown as ChromeHost,
  listen: FileDropListen = tauriListen,
): FileDropTransport | null {
  const webview = webviewFileDropHost(host);
  if (webview === null) return null;
  return {
    async begin(files) {
      const id = newDropId();
      let stop: (() => void) | null = null;
      let settled = false;
      let timer: ReturnType<typeof setTimeout> | undefined;
      let finish: (granted: boolean) => void = () => undefined;
      const granted = new Promise<boolean>((resolve) => {
        finish = (value) => {
          if (settled) return;
          settled = true;
          if (timer !== undefined) clearTimeout(timer);
          resolve(value);
        };
      });
      timer = setTimeout(() => finish(false), FILE_DROP_GRANT_TIMEOUT_MS);
      try {
        stop = await listen<{ id?: unknown }>(FILE_DROP_GRANTED_EVENT, (event) => {
          if (event.payload?.id === id) finish(true);
        });
      } catch {
        finish(false);
        return null;
      }
      if (settled) {
        stop?.();
        return null;
      }
      try {
        webview.postMessageWithAdditionalObjects({ kind: "yappers-file-drop", id }, files);
      } catch {
        finish(false);
        stop?.();
        return null;
      }
      const ok = await granted;
      stop?.();
      return ok ? id : null;
    },
  };
}
