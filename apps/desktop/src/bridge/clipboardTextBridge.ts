// The clipboard's text through the host (`clipboard_text.rs`), for the text-editing menu's Paste:
// the webview's own clipboard read needs a permission a desktop webview may never grant. `null`
// when the host has no path for this platform or the clipboard holds no text.

import { invoke } from "@tauri-apps/api/core";

export async function readClipboardText(): Promise<string | null> {
  try {
    const value = await invoke<unknown>("clipboard_read_text");
    return typeof value === "string" ? value : null;
  } catch {
    return null;
  }
}
