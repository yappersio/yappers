// YouTube links on macOS (`src-tauri/src/link_video_window.rs`). The app's page runs there from
// `tauri://localhost`, from which WebKit sends no Referer, and YouTube's embedded player refuses an
// embedder without one (error 153). So on macOS a YouTube embed plays in a small window of its own
// that loads YouTube's watch page; Windows and Linux keep the embedded player.
//   - `linkVideoWindowSupported` says whether this platform plays YouTube in such a window.
//   - `openLinkVideo` opens it for one embed (its owner, a token the embed chose) and closes any
//     other; `closeLinkVideo` closes it if that owner still owns it.
//   - `link-video-closed` names the owner of a window that closed, whichever way: its own close
//     button, another video, the owner's Stop, the app lock.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export const LINK_VIDEO_CLOSED_EVENT = "link-video-closed";

/** What a window plays: a YouTube video from a start in seconds, for one embed. */
export interface LinkVideoRequest {
  videoId: string;
  start: number | null;
  owner: string;
}

/** Whether this platform plays a YouTube embed in a window of its own; `false` when unknown. */
export async function linkVideoWindowSupported(): Promise<boolean> {
  try {
    return (await invoke<unknown>("link_video_window_supported")) === true;
  } catch {
    return false;
  }
}

/**
 * Plays the video in its own window for `owner`. Refused with `link_video_invalid`,
 * `link_video_unavailable` or `app_locked`.
 */
export async function openLinkVideo(request: LinkVideoRequest): Promise<void> {
  await invoke<unknown>("link_video_open", {
    videoId: request.videoId,
    start: request.start,
    owner: request.owner,
  });
}

/** Closes the window `owner` opened; one it no longer owns stays. */
export async function closeLinkVideo(owner: string): Promise<void> {
  await invoke<unknown>("link_video_close", { owner }).catch(() => undefined);
}

/** Hands on the owner of every window that closed. */
export function listenForLinkVideoClosed(onClosed: (owner: string) => void): Promise<UnlistenFn> {
  return listen<unknown>(LINK_VIDEO_CLOSED_EVENT, (message) => {
    if (typeof message.payload === "string") onClosed(message.payload);
  });
}
