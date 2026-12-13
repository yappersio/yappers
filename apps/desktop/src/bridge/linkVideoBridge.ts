// Whether the yappers.io video wrapper page is really there (`link_video_window.rs`): share each probe
// across players. Only a successful check lasts the whole session.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

const RETRY_MS = 30_000;
let retryAt = 0;
let answer: Promise<boolean> | null = null;

export type VideoControl =
  | { action: "load"; url: string }
  | { action: "play" | "pause" | "close" }
  | { action: "seek"; position: number }
  | { action: "rate"; rate: number };

export interface VideoRequest { id: number; command: VideoControl }

/** Only the native bridge supplies these events, after checking the verified manifest.
 * Attach after subscribing so a page loaded before its host panel never loses the first command. */
export function connectLinkVideo(instance: string, receive: (request: VideoRequest) => void) {
  const session = Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, "0")).join("");
  let closed = false;
  const send = (event: object) => {
    if (!closed) void invoke("webxdc_video_event", { instance, session, event }).catch(() => {});
  };
  const listener = listen<VideoRequest & { instance: string; session: string }>("webxdc-link-video", ({ payload }) => {
    if (!closed && payload?.instance === instance && payload.session === session) receive(payload);
  });
  void listener.then(() => send({ type: "ready" }), () => {});
  return {
    state(id: number, state: { phase: string; position: number; duration: number; rate: number; seekable: boolean; adjustable: boolean }) {
      send({ ...state, type: "state", id });
    },
    close() {
      closed = true;
      void listener.then((stop) => stop(), () => {});
    },
  };
}

/** Only a direct link needs a DNS preflight. Call after the session's IP decision. */
export async function canLoadVideo(directHost: string | null): Promise<boolean> {
  if (directHost !== null &&
      await invoke<unknown>("link_video_public_host", { host: directHost }).catch(() => false) !== true) return false;
  return linkVideoWrapperAvailable();
}

export function linkVideoWrapperAvailable(): Promise<boolean> {
  if (answer === null || Date.now() >= retryAt) {
    retryAt = Infinity;
    answer = invoke<unknown>("link_video_wrapper_available").then((value) => value === true, () => false)
      .then((available) => {
        if (!available) retryAt = Date.now() + RETRY_MS;
        return available;
      });
  }
  return answer;
}
