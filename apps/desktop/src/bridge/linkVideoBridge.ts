// macOS must open YouTube in the system browser: its local iframe lacks the Referer
// YouTube requires, and a remote Tauri webview would expose the application's IPC.
import { invoke } from "@tauri-apps/api/core";

export async function linkVideoBrowserRequired(): Promise<boolean> {
  try {
    return (await invoke<unknown>("link_video_browser_required")) === true;
  } catch {
    return false;
  }
}
