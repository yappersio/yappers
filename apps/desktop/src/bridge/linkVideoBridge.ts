// Whether the yappers.io video wrapper page is really there (`link_video_window.rs`): one request
// on the host, asked on the first play that needs it and kept for this session.

import { invoke } from "@tauri-apps/api/core";

let answer: Promise<boolean> | null = null;

export function linkVideoWrapperAvailable(): Promise<boolean> {
  answer ??= invoke<unknown>("link_video_wrapper_available").then((value) => value === true, () => false);
  return answer;
}
