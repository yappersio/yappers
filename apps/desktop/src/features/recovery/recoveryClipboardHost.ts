// The host's clipboard path for the recovery words (SEC-6): Windows and macOS put the phrase on
// the clipboard with the OS's exclusion hint and clear it after a minute from the host. A host
// without such a path (or a refused command) answers false and the webview's clipboard is used.

import { invoke } from "@tauri-apps/api/core";

/** Whether the host copied `phrase` with its exclusion hint and armed its own clear. */
export async function copyRecoveryWordsWithHost(phrase: string): Promise<boolean> {
  try {
    return (await invoke("recovery_clipboard_copy", { words: phrase })) === true;
  } catch {
    return false;
  }
}
