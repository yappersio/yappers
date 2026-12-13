// Whether the yappers.io video wrapper page is really there (`link_video_window.rs`): share each probe
// across players. Only a successful check lasts the whole session.

import { invoke } from "@tauri-apps/api/core";

const RETRY_MS = 30_000;
let retryAt = 0;
let answer: Promise<boolean> | null = null;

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
