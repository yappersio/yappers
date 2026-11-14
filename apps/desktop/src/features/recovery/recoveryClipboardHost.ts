// The host's clipboard path for the recovery words (SEC-6): Windows and macOS put the phrase on
// the clipboard with the OS's exclusion hint and clear it after a minute from the host. A host
// without such a path (or a refused command) answers false and the webview's clipboard is used.

import { invoke } from "@tauri-apps/api/core";

/** What the host's clipboard path did: copied, unavailable here, or refused. */
export type HostCopyOutcome = "copied" | "unsupported" | "failed";

/**
 * Whether the host copied `phrase` with its exclusion hint and armed its own
 * clear. `unsupported` means this platform has no hinted path and the
 * webview may copy; `failed` must not fall back to an unhinted copy.
 */
export async function copyRecoveryWordsWithHost(
  phrase: string,
): Promise<HostCopyOutcome> {
  try {
    return (await invoke("recovery_clipboard_copy", { words: phrase })) === true
      ? "copied"
      : "unsupported";
  } catch {
    return "failed";
  }
}
