// The window, for the panic shortcut (test round 1, T44): the shortcut works while Hub sits in the
// tray, so pressing it brings the window back for the password prompt and, if the prompt ends without
// a wipe, sends it back to the tray. Whether the window is showing and sending it back use
// `@tauri-apps/api/window` with the permissions `capabilities/main.json` already grants (visible,
// close, which the Rust close handler turns into a hide); bringing it back is Hub's own command,
// `summon_main_window` (`window_lifecycle.rs`: restore, show and focus, as the tray's Open does),
// because the capability list is pinned to the minimum and grants no show or focus. Every call is
// best effort, like `windowChromeBridge.ts`: in the preview and in tests there is no native window,
// and a failed window call never becomes an app error.

import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";

/** The subset of the Tauri window this bridge uses; tests pass a fake. */
export interface PanicWindow {
  isVisible(): Promise<boolean>;
  close(): Promise<void>;
}

function currentWindow(): PanicWindow | null {
  try {
    return getCurrentWindow();
  } catch {
    return null;
  }
}

const nativeSummon = (): Promise<void> => invoke("summon_main_window");

let resolveWindow: () => PanicWindow | null = currentWindow;
let summon: () => Promise<void> = nativeSummon;

/** Tests only: swaps the window and the summon command the bridge talks to. */
export function setPanicWindowForTest(
  next: (() => PanicWindow | null) | null,
  command: (() => Promise<void>) | null = null,
): void {
  resolveWindow = next ?? currentWindow;
  summon = command ?? nativeSummon;
}

/**
 * Brings the window to the front: restored, shown and focused. Resolves whether it sat hidden (in
 * the tray) before, so the caller can send it back; `false` where there is no native window, or
 * where it could not be told.
 */
export async function summonWindow(): Promise<boolean> {
  const window = resolveWindow();
  let hidden = false;
  if (window !== null) {
    try {
      hidden = !(await window.isVisible());
    } catch {
      // Unknown: treated as showing, so the window is never hidden on a guess.
    }
  }
  try {
    await summon();
  } catch {
    // No native window, or the command is refused: the prompt still opens inside the window.
  }
  return hidden;
}

/** Hides the window to the tray (the Rust close handler prevents the exit). */
export async function hideWindowToTray(): Promise<void> {
  const window = resolveWindow();
  if (window === null) return;
  try {
    await window.close();
  } catch {
    // No native window, or the call was refused: nothing to recover.
  }
}
